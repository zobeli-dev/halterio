// Native process counters for resource-profile.mjs. CPU time uses Mach ticks;
// footprint includes charged compressed/GPU memory that RSS alone misses.
#include <libproc.h>
#include <mach/mach_time.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>

// The main (UI) thread: libproc lists it first and names it "main".
static double main_thread_seconds(int pid) {
    uint64_t handles[4096];
    int bytes = proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, handles, sizeof handles);
    for (int i = 0; i < bytes / (int)sizeof handles[0]; i++) {
        struct proc_threadinfo info;
        if (proc_pidinfo(pid, PROC_PIDTHREADINFO, handles[i], &info, sizeof info) != sizeof info) continue;
        if (i == 0 || !strcmp(info.pth_name, "main"))
            return (info.pth_user_time + info.pth_system_time) / 1e9;
    }
    return -1;
}

int main(int argc, char **argv) {
    mach_timebase_info_data_t timebase;
    mach_timebase_info(&timebase);
    printf("[");
    int emitted = 0;
    for (int i = 1; i < argc; i++) {
        int pid = atoi(argv[i]);
        struct rusage_info_v4 usage = {0};
        if (pid <= 0 || proc_pid_rusage(pid, RUSAGE_INFO_V4, (rusage_info_t *)&usage)) continue;
        double seconds = (double)(usage.ri_user_time + usage.ri_system_time)
            * timebase.numer / timebase.denom / 1e9;
        printf("%s{\"pid\":%d,\"cpuSeconds\":%.9f,\"mainCpuSeconds\":%.9f,\"rssMiB\":%.6f,"
               "\"footprintMiB\":%.6f,\"lifetimePeakFootprintMiB\":%.6f,"
               "\"idleWakeups\":%llu}",
               emitted++ ? "," : "", pid, seconds, main_thread_seconds(pid),
               usage.ri_resident_size / 1048576.0, usage.ri_phys_footprint / 1048576.0,
               usage.ri_lifetime_max_phys_footprint / 1048576.0, usage.ri_pkg_idle_wkups);
    }
    puts("]");
}
