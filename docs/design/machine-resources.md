# Resources per computer (T16)

Settings → Devices shows, under each computer that is online, one line:
CPU share and core count (the one-minute load average until a second reading
gives a share), memory used of total, free disk on the volume holding the
engine's data directory, and how much memory Halterio itself (the engine and
every process tree it started: agent CLIs, terminals, tool servers) uses there.

- **RPC.** `MachineUsage` (`crates/engine/src/machine_usage.rs`), no
  parameters, device-addressable (`targetDeviceId`, over the account relay and
  Direct Link). Direct Link scope: `observe`. It returns totals only, never a
  process name, path or command line, which is why `ProcessUsage` (with the
  per-process tree for Settings → About → Performance) stays local only.
- **No idle cost.** The reply is cumulative counters; the engine keeps no state
  and runs nothing between calls. The app asks only while the Devices page is
  rendering in a window that is in front (`settings/device_resources.rs`): a
  reading on open, a second after one second, then one every five seconds,
  stopping ten seconds after the page last rendered. Each call runs on the
  engine's blocking pool (a process-table walk of a few milliseconds).
- **Samplers.** Linux: `/proc/stat` (iowait counts as idle), `/proc/meminfo`
  (`MemAvailable`), `getloadavg`, `statvfs`. macOS: Mach `HOST_CPU_LOAD_INFO`
  and `HOST_VM_INFO64` (available = free + inactive pages), `hw.memsize`,
  `getloadavg`, `statvfs`. Windows: `GetSystemTimes`, `GlobalMemoryStatusEx`,
  `GetDiskFreeSpaceExW`; no load average. A counter a platform can't read is
  left out and its part of the line is not shown.
- **Older engines.** An engine without the call answers "unknown method" (or,
  as a Direct Link host, refuses it): that computer shows no line and isn't
  asked again while the page lives.
- **Cloud.** The Cloud row stands for the account, not a machine, so it gets no
  line.
- **Terminals.** A shell on another computer is the existing session or project
  terminal there (`OpenTerminal` with `targetDeviceId`); over Direct Link it
  needs the `terminal` scope, which a computer is never given by default.
  `remote_link.rs::a_paired_computer_with_the_terminal_scope_drives_a_shell_on_the_host`
  covers it. There is no device-level terminal without a project.
