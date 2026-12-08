/* Loimi product-scene guest init: mount proc/sys/dev, run /init.sh, print the
 * combined result to serial, then power off.
 *
 * Serial protocol (single marker):
 *   LOIMI_VM_RESULT=<exit-code>
 * where <exit-code> is /init.sh's exit status (0 = all role checks passed).
 * Role-specific markers are printed by /init.sh and its children, in order,
 * before this final marker.
 */
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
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

    printf("=== LOIMI product guest init starting ===\n");
    fflush(stdout);

    int rc = run_exit("sh /init.sh");
    printf("LOIMI_VM_RESULT=%d\n", rc);
    fflush(stdout);
    sleep(2);
    sync();
    reboot(RB_POWER_OFF);
    return 0;
}
