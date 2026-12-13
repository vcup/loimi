#!/usr/bin/env python3
"""Explicit, ownership-scoped libvirt VM verification helper.

Every command requires --name and --uri.  Resources are recorded in a local
receipt before mutation.  Cleanup refuses missing or mismatched receipts and
never adopts a pre-existing domain or volume.
"""

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from pathlib import Path
from xml.sax.saxutils import escape

NAME_PATTERN = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$")
CAPTURE_STAGES = False
STAGE_RESULTS = []


class VMError(RuntimeError):
    def __init__(self, message, status="failed", cleanup=None):
        super().__init__(message)
        self.status = status
        self.cleanup = cleanup


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def emit(document):
    if CAPTURE_STAGES:
        STAGE_RESULTS.append(document)
    else:
        print(json.dumps(document, indent=2, ensure_ascii=False))


def receipt_path(arguments):
    return arguments.state_dir / f"{arguments.name}.json"


def save_receipt(path, receipt):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        json.dump(receipt, stream, indent=2)
        stream.write("\n")
    os.replace(temporary, path)


def load_receipt(arguments):
    path = receipt_path(arguments)
    if not path.is_file():
        raise VMError("ownership receipt is missing; refusing to inspect or delete resources")
    try:
        receipt = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise VMError(f"ownership receipt is invalid: {error}") from error
    if receipt.get("name") != arguments.name or receipt.get("uri") != arguments.uri:
        raise VMError("ownership receipt identity does not match --name/--uri")
    if receipt.get("task") != "loimi-verification":
        raise VMError("ownership receipt was not created by this verification task")
    return receipt


class Libvirt:
    def __init__(self, uri, dry_run, timeout=30, deadline=None):
        self.uri = uri
        self.dry_run = dry_run
        self.timeout = timeout
        self.deadline = deadline
        self.executable = shutil.which("virsh")

    def probe(self, *arguments):
        if self.dry_run:
            return 0, "", ""
        if self.executable is None:
            raise VMError("dependency virsh is not installed or not executable", "unavailable")
        timeout = self.timeout
        if self.deadline is not None:
            remaining = self.deadline - time.monotonic()
            if remaining <= 0:
                raise VMError("cleanup budget exhausted", "blocked")
            timeout = min(timeout, remaining)
        process = None
        try:
            process = subprocess.Popen(["virsh", "--connect", self.uri, *arguments], text=True,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                       start_new_session=True)
            stdout, stderr = process.communicate(timeout=timeout)
            return process.returncode, stdout, stderr
        except subprocess.TimeoutExpired as error:
            cleanup = {"process_group_killed": False, "escalated_to_sigkill": False}
            try:
                os.killpg(process.pid, signal.SIGTERM)
                cleanup["process_group_killed"] = True
                process.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                cleanup["escalated_to_sigkill"] = True
                os.killpg(process.pid, signal.SIGKILL)
                process.communicate()
            raise VMError(f"virsh {' '.join(arguments)} timed out after {timeout} seconds",
                          cleanup=cleanup) from error
        except OSError as error:
            raise VMError(f"libvirt execution environment unavailable: {error}", "unavailable") from error

    def command(self, *arguments, check=True):
        returncode, stdout, stderr = self.probe(*arguments)
        if check and returncode != 0:
            message = f"virsh {' '.join(arguments)} failed ({returncode}): {stderr.strip()}"
            environment_markers = (
                "failed to connect", "no such file or directory", "permission denied",
                "operation not permitted", "connection refused",
            )
            if any(marker in stderr.lower() for marker in environment_markers):
                raise VMError(message, "unavailable")
            raise VMError(message)
        return stdout if returncode == 0 else ""

    def dominfo(self, name):
        return self.command("dominfo", name)


def domain_exists(libvirt, name):
    libvirt.command("list", "--all")
    output = libvirt.command("list", "--all", "--name")
    return name in output.splitlines()


def preflight(arguments):
    libvirt = Libvirt(arguments.uri, arguments.dry_run, arguments.virsh_timeout, getattr(arguments, "cleanup_deadline", None))
    actions = [["virsh", "--version"], ["virsh", "--connect", arguments.uri, "list", "--all"]]
    version = libvirt.command("--version") if not arguments.dry_run else None
    exists = domain_exists(libvirt, arguments.name)
    if exists:
        raise VMError(f"domain {arguments.name} already exists; refusing to adopt or overwrite it")
    emit({"status": "passed" if not arguments.dry_run else "planned", "uri": arguments.uri,
          "name": arguments.name, "actions": actions, "virsh_version": version,
          "domain_exists": False})


def domain_xml(arguments, pool, volume):
    name = escape(arguments.name)
    if arguments.boot_mode == "direct":
        return f"""<domain type='kvm'>
  <name>{name}</name>
  <memory unit='MiB'>1024</memory>
  <vcpu>1</vcpu>
  <os>
    <type arch='x86_64' machine='pc'>hvm</type>
    <kernel>{escape(str(arguments.kernel))}</kernel>
    <initrd>{escape(str(arguments.initramfs))}</initrd>
    <cmdline>{escape(arguments.cmdline)}</cmdline>
  </os>
  <features><acpi/></features>
  <devices>
    <serial type='file'>
      <source path='{escape(str(arguments.serial_log))}'/>
      <target type='isa-serial' port='0'/>
    </serial>
  </devices>
</domain>
"""
    return f"""<domain type='kvm'>
  <name>{name}</name>
  <memory unit='MiB'>512</memory>
  <vcpu>1</vcpu>
  <os><type arch='x86_64' machine='pc'>hvm</type><boot dev='hd'/></os>
  <features><acpi/></features>
  <devices>
    <disk type='volume' device='disk'>
      <driver name='qemu' type='qcow2'/>
      <source pool='{escape(pool)}' volume='{escape(volume)}'/>
      <target dev='vda' bus='virtio'/>
    </disk>
    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0'/></channel>
  </devices>
</domain>
"""


def _build_manifest_binding(initramfs):
    if initramfs is None:
        return {}
    candidates = [Path(str(initramfs) + ".manifest.json"), Path(initramfs).with_suffix(".manifest.json")]
    manifest = next((path for path in candidates if path.is_file()), None)
    if manifest is None:
        return {}
    root = Path(__file__).resolve().parents[1]
    sources = {}
    for relative in ("harness/vm/init.c", "harness/vm/build_initramfs.py"):
        source = root / relative
        if source.is_file():
            sources[relative] = hashlib.sha256(source.read_bytes()).hexdigest()
    manifest_bytes = manifest.read_bytes()
    try:
        document = json.loads(manifest_bytes)
        manifest_sources = document.get("sources", {})
    except (json.JSONDecodeError, AttributeError):
        document = {}
        manifest_sources = {}
    if isinstance(manifest_sources, dict):
        sources.update({name: digest for name, digest in manifest_sources.items()
                        if isinstance(name, str) and name and isinstance(digest, str) and digest})
    binding = {"build_manifest": str(manifest.resolve()),
               "build_manifest_sha256": hashlib.sha256(manifest_bytes).hexdigest(),
               "build_sources": sources}
    object_sha256 = document.get("object_sha256")
    if isinstance(object_sha256, str) and re.fullmatch(r"[0-9a-fA-F]{64}", object_sha256):
        binding["object_sha256"] = object_sha256
    object_bytes = document.get("object_bytes")
    if isinstance(object_bytes, int) and not isinstance(object_bytes, bool) and object_bytes >= 0:
        binding["object_bytes"] = object_bytes
    return binding


def _boot_identity(arguments):
    if arguments.boot_mode != "direct":
        return {}
    identity = {"kernel": str(arguments.kernel) if arguments.kernel else None,
                "initramfs": str(arguments.initramfs) if arguments.initramfs else None,
                "cmdline": arguments.cmdline, "kernel_sha256": None, "initramfs_sha256": None}
    try:
        identity["kernel_sha256"] = hashlib.sha256(arguments.kernel.read_bytes()).hexdigest()
        identity["initramfs_sha256"] = hashlib.sha256(arguments.initramfs.read_bytes()).hexdigest()
    except (OSError, AttributeError):
        pass
    identity.update(_build_manifest_binding(arguments.initramfs))
    return identity


def up(arguments):
    libvirt = Libvirt(arguments.uri, arguments.dry_run, arguments.virsh_timeout, getattr(arguments, "cleanup_deadline", None))
    path = receipt_path(arguments)
    if path.exists():
        raise VMError("ownership receipt already exists; use run or down for the owned VM")
    direct = arguments.boot_mode == "direct"
    if direct:
        for label in ("kernel", "initramfs"):
            value = getattr(arguments, label)
            if value is None:
                raise VMError(f"--{label} must name an existing file for direct boot", "unavailable")
            value = value.resolve()
            setattr(arguments, label, value)
            if not value.is_file():
                raise VMError(f"--{label} must name an existing file for direct boot", "unavailable")
        if arguments.serial_log is None:
            raise VMError("--serial-log is required for direct boot")
        arguments.serial_log = arguments.serial_log.resolve()
        if arguments.serial_log.exists():
            raise VMError("--serial-log already exists; refusing to overwrite foreign evidence")
        arguments.cmdline = arguments.cmdline or "console=ttyS0"
    else:
        if arguments.pool is None or arguments.image is None:
            raise VMError("image boot requires --pool and --image")
        if not arguments.image.is_file():
            raise VMError(f"base image does not exist: {arguments.image}", "unavailable")
    if arguments.dry_run:
        volume = f"{arguments.name}-root.qcow2"
        if direct:
            actions = [["virsh", "--connect", arguments.uri, "define", "<generated-direct-kernel-xml>"],
                       ["virsh", "--connect", arguments.uri, "start", arguments.name]]
        else:
            actions = [["virsh", "--connect", arguments.uri, "vol-create-as", arguments.pool,
                        volume, f"{arguments.disk_size_gib}G", "--format", "qcow2"],
                       ["virsh", "--connect", arguments.uri, "vol-upload", "--pool", arguments.pool,
                        "--vol", volume, "--offset", "0", str(arguments.image)],
                       ["virsh", "--connect", arguments.uri, "define", "<generated-domain-xml>"],
                       ["virsh", "--connect", arguments.uri, "start", arguments.name]]
        emit({"status": "planned", "name": arguments.name, "uri": arguments.uri,
              "boot_mode": arguments.boot_mode, "actions": actions})
        return
    if domain_exists(libvirt, arguments.name):
        raise VMError(f"domain {arguments.name} already exists; refusing to adopt it")
    if direct:
        arguments.serial_log.parent.mkdir(parents=True, exist_ok=True)
    if not direct:
        # A storage-pool collision is also foreign until this task creates it.
        volume_check, _, _ = libvirt.probe("vol-info", "--pool", arguments.pool,
                                           "--vol", f"{arguments.name}-root.qcow2")
        if volume_check == 0:
            raise VMError(f"volume {arguments.name}-root.qcow2 already exists; refusing to adopt it")
    receipt = {
        "schema_version": 1, "task": "loimi-verification", "name": arguments.name,
        "uri": arguments.uri, "boot_mode": arguments.boot_mode, "pool": arguments.pool,
        "volume": None if direct else f"{arguments.name}-root.qcow2",
        "image": None if direct else str(arguments.image),
        "kernel": str(arguments.kernel) if direct else None,
        "initramfs": str(arguments.initramfs) if direct else None,
        "kernel_sha256": hashlib.sha256(arguments.kernel.read_bytes()).hexdigest() if direct else None,
        "initramfs_sha256": hashlib.sha256(arguments.initramfs.read_bytes()).hexdigest() if direct else None,
        **(_build_manifest_binding(arguments.initramfs) if direct else {}),
        "cmdline": arguments.cmdline if direct else None,
        "serial_log": str(arguments.serial_log) if direct else None,
        "created_at": utc_now(), "volume_created": False, "volume_create_attempted": False,
        "domain_defined": False, "domain_define_attempted": False,
        "domain_created": False, "domain_started": False, "domain_uuid": None, "resources_created": False,
    }
    save_receipt(path, receipt)
    if not direct:
        receipt["volume_create_attempted"] = True
        save_receipt(path, receipt)
        libvirt.command("vol-create-as", arguments.pool, receipt["volume"],
                        f"{arguments.disk_size_gib}G", "--format", "qcow2")
        receipt["volume_created"] = True
        save_receipt(path, receipt)
        libvirt.command("vol-upload", "--pool", arguments.pool, "--vol", receipt["volume"],
                        "--offset", "0", str(arguments.image))
    with tempfile.NamedTemporaryFile("w", suffix=".xml", encoding="utf-8", delete=False) as stream:
        stream.write(domain_xml(arguments, arguments.pool, receipt["volume"]))
        xml_path = Path(stream.name)
    receipt["domain_define_attempted"] = True
    save_receipt(path, receipt)
    try:
        libvirt.command("define", str(xml_path))
    finally:
        xml_path.unlink(missing_ok=True)
    receipt["domain_defined"] = True
    save_receipt(path, receipt)
    info = libvirt.dominfo(arguments.name)
    match = re.search(r"^UUID:\s*(\S+)", info, re.MULTILINE)
    if not match:
        raise VMError("domain was defined but libvirt did not return its UUID; receipt retained for recovery")
    receipt.update(domain_created=True, domain_uuid=match.group(1), resources_created=True)
    save_receipt(path, receipt)
    libvirt.command("start", arguments.name)
    receipt["domain_started"] = True
    save_receipt(path, receipt)
    emit({"status": "passed", "name": arguments.name, "uri": arguments.uri,
          "boot_mode": arguments.boot_mode, "domain_uuid": receipt["domain_uuid"],
          "domain_started": True, "receipt": str(path), **_boot_identity(arguments)})


def _guest_exec(libvirt, arguments):
    request = json.dumps({"execute": "guest-exec", "arguments": {
        "path": "/bin/sh", "arg": ["-c", arguments.command], "capture-output": True,
    }})
    response = json.loads(libvirt.command("qemu-agent-command", arguments.name, request))
    if "error" in response:
        raise VMError(f"QEMU guest-exec failed: {response['error']}")
    pid = response["return"]["pid"]
    deadline = time.monotonic() + arguments.timeout_seconds
    while time.monotonic() < deadline:
        status = json.loads(libvirt.command("qemu-agent-command", arguments.name,
                                           json.dumps({"execute": "guest-exec-status", "arguments": {"pid": pid}})))
        if "error" in status:
            raise VMError(f"QEMU guest-exec-status failed: {status['error']}")
        if status["return"].get("exited"):
            decoded = base64.b64decode(status["return"].get("out-data", "")).decode(errors="replace")
            return {"pid": pid, "exit_code": status["return"].get("exitcode"),
                    "stdout": decoded,
                    "stderr": base64.b64decode(status["return"].get("err-data", "")).decode(errors="replace")}
        time.sleep(0.5)
    raise VMError(f"guest command timed out after {arguments.timeout_seconds} seconds")


SERIAL_STAGES = (
    ("LOIMI_STAGE_STATIC_EXIT", 1),
    ("LOIMI_STAGE_INTEGRATION_EXIT", 2),
    ("LOIMI_STAGE_BUILD_EXIT", 4),
)
MARKER_CONTRACT = "LOIMI_STAGE_STATIC_EXIT,LOIMI_STAGE_INTEGRATION_EXIT,LOIMI_STAGE_BUILD_EXIT,LOIMI_VM_RESULT; failure-mask static=1 integration=2 build=4 success=0"


def _serial_result(libvirt, arguments, receipt):
    serial_log = Path(receipt["serial_log"])
    deadline = time.monotonic() + arguments.timeout_seconds
    pattern = re.compile(r"^(LOIMI_STAGE_(?:STATIC|INTEGRATION|BUILD)_EXIT|LOIMI_VM_RESULT)=(-?\d+)$", re.MULTILINE)
    while time.monotonic() < deadline:
        if serial_log.is_file():
            text = serial_log.read_text(encoding="utf-8", errors="replace")
            matches = list(pattern.finditer(text))
            if len(matches) >= 4:
                names = [match.group(1) for match in matches]
                expected_names = [name for name, _ in SERIAL_STAGES] + ["LOIMI_VM_RESULT"]
                stages = []
                mask = 0
                errors = []
                if names != expected_names:
                    errors.append("serial markers are missing, duplicated, or out of order")
                for index, (name, bit) in enumerate(SERIAL_STAGES):
                    value = int(matches[index].group(2)) if index < len(matches) else None
                    stages.append({"name": name, "exit_code": value, "bit": bit})
                    if value != 0:
                        mask |= bit
                    elif value is None:
                        errors.append(f"missing stage marker: {name}")
                final_mask = int(matches[3].group(2))
                if final_mask != mask:
                    errors.append("final mask does not match passed stage bits")
                if mask != 0:
                    errors.append("one or more verification stages failed")
                return {"exit_code": 0 if not errors else 1, "mask": final_mask,
                        "expected_mask": mask, "stages": stages, "serial_log": str(serial_log),
                        "marker": f"LOIMI_VM_RESULT={final_mask}", "errors": errors,
                        "marker_contract": MARKER_CONTRACT, "valid": not errors}
        time.sleep(0.2)
    raise VMError(f"serial result marker timed out after {arguments.timeout_seconds} seconds")


def run(arguments):
    libvirt = Libvirt(arguments.uri, arguments.dry_run, arguments.virsh_timeout, getattr(arguments, "cleanup_deadline", None))
    receipt = None
    if receipt_path(arguments).is_file():
        receipt = load_receipt(arguments)
    if arguments.dry_run:
        direct = receipt and receipt.get("boot_mode") == "direct"
        actions = [["read-serial-log", receipt["serial_log"]]] if direct else [
            ["virsh", "qemu-agent-command", arguments.name, "guest-exec"],
            ["virsh", "qemu-agent-command", arguments.name, "guest-exec-status"],
        ]
        document = {"status": "planned", "name": arguments.name, "uri": arguments.uri,
                    "actions": actions}
        if direct:
            document["marker_contract"] = MARKER_CONTRACT
        else:
            document["command"] = arguments.command
        emit(document)
        return
    if receipt is None:
        receipt = load_receipt(arguments)
    if not receipt.get("domain_created") or not receipt.get("domain_uuid"):
        raise VMError("owned domain is not fully created; run up first")
    if receipt.get("boot_mode") == "direct":
        result = _serial_result(libvirt, arguments, receipt)
    else:
        if not arguments.command:
            raise VMError("--command is required for image boot")
        result = _guest_exec(libvirt, arguments)
    failed = result["exit_code"] != 0
    document = {"status": "failed" if failed else "passed", "name": arguments.name,
                "uri": arguments.uri, "exit_code": result["exit_code"], "result": result}
    if receipt.get("boot_mode") == "direct":
        document["marker_contract"] = MARKER_CONTRACT
        receipt["run_result"] = result
        receipt["marker_contract"] = MARKER_CONTRACT
        save_receipt(receipt_path(arguments), receipt)
    else:
        document["command"] = arguments.command
    emit(document)
    if failed:
        raise SystemExit(result["exit_code"] if receipt.get("boot_mode") == "direct" else 1)


def collect(arguments):
    path = receipt_path(arguments)
    if arguments.dry_run:
        emit({"status": "planned", "name": arguments.name, "uri": arguments.uri,
              "actions": [["virsh", "dominfo", arguments.name],
                          ["virsh", "dumpxml", arguments.name]]})
        return
    if not path.exists() and arguments.if_present:
        emit({"status": "passed", "name": arguments.name, "uri": arguments.uri,
              "reason": "no ownership receipt; no VM evidence to collect"})
        return
    receipt = load_receipt(arguments)
    if arguments.if_present and not receipt.get("domain_created"):
        emit({"status": "passed", "name": arguments.name, "uri": arguments.uri,
              "reason": "owned domain has not been created; no VM evidence to collect"})
        return
    if not receipt.get("domain_created"):
        raise VMError("owned domain has not been created")
    libvirt = Libvirt(arguments.uri, False, arguments.virsh_timeout, getattr(arguments, "cleanup_deadline", None))
    directory = arguments.evidence_dir / arguments.name
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "dominfo.txt").write_text(libvirt.dominfo(arguments.name), encoding="utf-8")
    (directory / "domain.xml").write_text(libvirt.command("dumpxml", arguments.name), encoding="utf-8")
    files = ["dominfo.txt", "domain.xml", "vm-receipt.json"]
    if receipt.get("boot_mode") == "direct":
        serial_log = Path(receipt["serial_log"])
        if not serial_log.is_file():
            raise VMError("owned serial log is missing")
        shutil.copyfile(serial_log, directory / "serial.log")
        files.append("serial.log")
    save_receipt(directory / "vm-receipt.json", receipt)
    emit({"status": "passed", "name": arguments.name, "evidence_dir": str(directory),
          "files": files})


def down(arguments):
    path = receipt_path(arguments)
    libvirt = Libvirt(arguments.uri, arguments.dry_run, arguments.virsh_timeout, getattr(arguments, "cleanup_deadline", None))
    if arguments.dry_run:
        if not path.exists():
            emit({"status": "planned", "name": arguments.name, "uri": arguments.uri,
                  "actions": [], "warning": "no ownership receipt; real cleanup has nothing to remove"})
            return
        receipt = load_receipt(arguments)
        actions = [["virsh", "undefine", arguments.name]]
        if receipt.get("boot_mode") != "direct" and receipt.get("volume_created"):
            actions.append(["virsh", "vol-delete", "--pool", receipt["pool"], "--vol", receipt["volume"]])
        emit({"status": "planned", "name": arguments.name, "uri": arguments.uri,
              "actions": actions})
        return
    if not path.exists() and arguments.if_present:
        emit({"status": "passed", "name": arguments.name, "uri": arguments.uri,
              "reason": "no ownership receipt; no resources to remove"})
        return
    receipt = load_receipt(arguments)
    if not receipt.get("resources_created"):
        if receipt.get("volume_create_attempted") and not receipt.get("volume_created"):
            raise VMError("volume creation outcome is unknown; receipt retained for recovery", "blocked")
        if receipt.get("domain_define_attempted") and not receipt.get("domain_defined"):
            raise VMError("domain definition outcome is unknown; receipt retained for recovery", "blocked")
    try:
        info = libvirt.dominfo(arguments.name)
    except VMError:
        returncode, output, _ = libvirt.probe("list", "--all", "--name")
        if returncode != 0:
            raise
        if arguments.name in output.splitlines():
            raise
        info = None
    owned_domain = bool(receipt.get("domain_defined") or receipt.get("resources_created"))
    if info and not owned_domain:
        raise VMError("domain exists without ownership evidence; refusing deletion")
    deleted = []
    volume_info = None
    volume_exists = False
    if receipt.get("volume_created"):
        returncode, volume_info, _ = libvirt.probe("vol-info", "--pool", receipt["pool"],
                                                    "--vol", receipt["volume"])
        volume_exists = returncode == 0
        if volume_exists:
            key = re.search(r"^Key:\s*(\S+)", volume_info, re.MULTILINE)
            if not key or key.group(1) != f"{receipt['pool']}/{receipt['volume']}":
                raise VMError("volume key does not match ownership receipt; refusing deletion")
    if info:
        match = re.search(r"^UUID:\s*(\S+)", info, re.MULTILINE)
        name_match = re.search(r"^Name:\s*(\S+)", info, re.MULTILINE)
        if not match or not name_match or name_match.group(1) != arguments.name:
            raise VMError("domain identity is incomplete; refusing deletion")
        if receipt.get("domain_uuid") and match.group(1) != receipt["domain_uuid"]:
            raise VMError("domain UUID does not match ownership receipt; refusing deletion")
        if re.search(r"^State:\s*running", info, re.MULTILINE | re.IGNORECASE):
            libvirt.command("destroy", arguments.name)
        libvirt.command("undefine", arguments.name)
        deleted.append("domain")
        try:
            libvirt.dominfo(arguments.name)
        except VMError:
            returncode, output, _ = libvirt.probe("list", "--all", "--name")
            if returncode != 0 or arguments.name in output.splitlines():
                raise VMError("domain postcheck failed after undefine; receipt retained")
        else:
            raise VMError("domain postcheck failed after undefine; receipt retained")
    if receipt.get("volume_created") and volume_exists:
        libvirt.command("vol-delete", "--pool", receipt["pool"], "--vol", receipt["volume"])
        returncode, _, _ = libvirt.probe("vol-info", "--pool", receipt["pool"], "--vol", receipt["volume"])
        if returncode == 0:
            raise VMError("volume postcheck failed after deletion; receipt retained")
        deleted.append("volume")
    path.unlink()
    emit({"status": "passed", "name": arguments.name, "uri": arguments.uri,
          "deleted": deleted, "receipt_removed": True, "postcheck": "passed",
          "partial_cleanup": not receipt.get("resources_created")})


def lifecycle(arguments):
    global CAPTURE_STAGES, STAGE_RESULTS
    CAPTURE_STAGES = True
    STAGE_RESULTS = []
    arguments.if_present = True
    stages = {}
    original_exit = 0
    interrupted = False

    def interrupt(signum, frame):
        nonlocal interrupted
        if interrupted:
            return
        interrupted = True
        raise VMError(f"received signal {signum}", "failed")

    def stage(name, function):
        try:
            function(arguments)
            return STAGE_RESULTS[-1]
        except SystemExit as error:
            return {"status": "failed", "exit_code": error.code or 1, "reason": "stage returned nonzero"}
        except (Exception, KeyboardInterrupt) as error:
            document = {"status": getattr(error, "status", "failed"), "reason": str(error)}
            if getattr(error, "cleanup", None) is not None:
                document["cleanup"] = error.cleanup
            return document

    previous = {}
    for signum in (signal.SIGTERM, signal.SIGINT):
        previous[signum] = signal.signal(signum, interrupt)
    try:
        for name, function in (("preflight", preflight), ("up", up), ("run", run)):
            stages[name] = stage(name, function)
            if stages[name].get("status") != "passed":
                original_exit = stages[name].get("exit_code", 1) or 1
                if name == "run" and isinstance(stages[name].get("result"), dict):
                    original_exit = stages[name]["result"].get("exit_code", 1) or 1
                break
    finally:
        arguments.cleanup_deadline = time.monotonic() + 180
        stages["collect"] = stage("collect", collect)
        stages["down"] = stage("down", down)
        for signum, handler in previous.items():
            signal.signal(signum, handler)
        CAPTURE_STAGES = False
    statuses = [item.get("status") for item in stages.values()]
    if "failed" in statuses:
        status = "failed"
    elif "unavailable" in statuses:
        status = "unavailable"
    elif statuses and all(value == "passed" for value in statuses):
        status = "passed"
    else:
        status = "blocked"
    summary = {
        "status": status, "name": arguments.name, "uri": arguments.uri,
        "boot_mode": arguments.boot_mode, "stages": stages,
        "partial_cleanup": any(item.get("partial_cleanup") for item in stages.values()),
        **_boot_identity(arguments),
        "cleanup": {"collect": stages["collect"].get("status"),
                    "down": stages["down"].get("status"),
                    "completed": stages["collect"].get("status") == "passed" and stages["down"].get("status") == "passed"},
    }
    emit(summary)
    return 0 if status == "passed" else original_exit or 1


def identity_parser(parser):
    parser.add_argument("--name", required=True, help="explicit VM name owned by this invocation")
    parser.add_argument("--uri", required=True, help="explicit libvirt URI, e.g. qemu:///system")
    parser.add_argument("--state-dir", type=Path, default=Path("artifacts/verification/vm-state"))
    parser.add_argument("--dry-run", action="store_true", help="print planned actions without mutation")
    parser.add_argument("--virsh-timeout", type=float, default=30,
                        help="per-virsh-command timeout in seconds (default: 30)")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("preflight", "up", "run", "collect", "down", "lifecycle"):
        command = commands.add_parser(name)
        identity_parser(command)
        if name in ("up", "lifecycle"):
            command.add_argument("--boot-mode", choices=("image", "direct"), default="image")
            command.add_argument("--pool", help="explicit storage pool (image boot)")
            command.add_argument("--image", type=Path, help="existing qcow2 base image (image boot)")
            command.add_argument("--disk-size-gib", type=int, default=8)
            command.add_argument("--kernel", type=Path, help="host kernel for direct boot")
            command.add_argument("--initramfs", type=Path, help="host initramfs for direct boot")
            command.add_argument("--cmdline", help="direct kernel command line")
            command.add_argument("--serial-log", type=Path, help="new serial log for direct boot")
        if name in ("run", "lifecycle"):
            command.add_argument("--command", help="command executed by QEMU guest agent (image boot)")
            command.add_argument("--timeout-seconds", type=int, default=300)
        if name in ("collect", "lifecycle"):
            command.add_argument("--evidence-dir", type=Path, default=Path("artifacts/verification/vm"))
        if name == "collect":
            command.add_argument("--if-present", action="store_true",
                                 help="succeed without mutation when no owned domain evidence exists")
        if name == "down":
            command.add_argument("--if-present", action="store_true",
                                 help="succeed without mutation when no ownership receipt exists")
        if name in ("run", "lifecycle"):
            command.epilog = "Direct boot requires ordered stage markers and failure-mask 1|2|4, summary 0."
        if name in ("up", "lifecycle"):
            command.epilog = "Direct boot requires --kernel, --initramfs and --serial-log; image boot requires --pool and --image."
    arguments = parser.parse_args(argv)
    try:
        if not NAME_PATTERN.fullmatch(arguments.name):
            raise VMError("--name must be a safe libvirt domain name")
        if not arguments.uri.startswith("qemu://") or any(character.isspace() for character in arguments.uri):
            raise VMError("--uri must be an explicit libvirt URI")
        return {"preflight": preflight, "up": up, "run": run, "collect": collect,
                "down": down, "lifecycle": lifecycle}[arguments.action](arguments)
    except VMError as error:
        print(f"libvirt_vm: {error}", file=sys.stderr)
        document = {"status": error.status, "name": arguments.name, "uri": arguments.uri, "reason": str(error)}
        if error.cleanup is not None:
            document["cleanup"] = error.cleanup
        emit(document)
        return 1
    except (json.JSONDecodeError, ET.ParseError) as error:
        print(f"libvirt_vm: invalid libvirt response: {error}", file=sys.stderr)
        emit({"status": "failed", "reason": f"invalid libvirt response: {error}"})
        return 1


if __name__ == "__main__":
    sys.exit(main())
