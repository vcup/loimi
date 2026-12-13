/* Loimi guest init: mount proc/sys/dev, run the three verify stages in order,
 * print per-stage exit codes and a combined bitmask to serial, then power off.
 *
 * Serial protocol (in this exact order):
 *   LOIMI_STAGE_STATIC_EXIT=<rc>
 *   LOIMI_STAGE_INTEGRATION_EXIT=<rc>
 *   LOIMI_STAGE_BUILD_EXIT=<rc>
 *   LOIMI_VM_RESULT=<bitmask>
 * where bitmask = (static!=0 ? 1 : 0) | (integration!=0 ? 2 : 0) | (build!=0 ? 4 : 0).
 */
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <stdarg.h>
#include <unistd.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>

static int run_exit(const char *cmd) {
    int st = system(cmd);
    if (st == -1) return 255;
    if (WIFEXITED(st)) return WEXITSTATUS(st);
    return 128;
}

static int sh(const char *fmt, ...) {
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    return run_exit(buf);
}

int main(void) {
    mkdir("/proc", 0555);
    mkdir("/sys", 0555);
    mkdir("/dev", 0755);
    mkdir("/tmp", 01777);
    mkdir("/root", 0700);
    mount("proc", "/proc", "proc", 0, NULL);
    mount("sysfs", "/sys", "sysfs", 0, NULL);
    mount("devtmpfs", "/dev", "devtmpfs", 0, NULL);
    setenv("PATH", "/usr/bin:/bin:/usr/sbin:/sbin", 1);
    setenv("HOME", "/root", 1);
    setenv("LC_ALL", "C", 1);
    setenv("GIT_PAGER", "cat", 1);

    printf("=== LOIMI guest init starting ===\n");
    sh("uname -a");
    sh("id");
    sh("python3 --version");
    sh("make --version | head -n1");
    sh("bash --version | head -n1");
    sh("git --version");
    sh("pwd");
    sh("env | sort | head -n40");
    fflush(stdout);

    int s = 0, f = 0, b = 0;

    printf("=== LOIMI_STAGE static ===\n");
    fflush(stdout);
    s = sh("cd /repo && make verify-static");
    printf("LOIMI_STAGE_STATIC_EXIT=%d\n", s);
    fflush(stdout);

    printf("=== LOIMI_STAGE integration ===\n");
    fflush(stdout);
    f = sh("cd /repo && make test-guest-integration");
    printf("LOIMI_STAGE_INTEGRATION_EXIT=%d\n", f);
    fflush(stdout);

    printf("=== LOIMI_STAGE build ===\n");
    fflush(stdout);
    b = sh("cd /repo && make verify-build");
    printf("LOIMI_STAGE_BUILD_EXIT=%d\n", b);
    fflush(stdout);

    int combined = (s == 0 ? 0 : 1) | (f == 0 ? 0 : 2) | (b == 0 ? 0 : 4);
    printf("LOIMI_VM_RESULT=%d\n", combined);
    fflush(stdout);
    sleep(2);
    sync();
    reboot(RB_POWER_OFF);
    return 0;
}
