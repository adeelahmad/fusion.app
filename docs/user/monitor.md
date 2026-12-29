# Monitor: processor, memory and graphics, live

**Settings › Monitor** shows how busy this machine is, live: a reading every 2 seconds, the last 10 minutes kept.
While no window has Fusion open and Fusion has nothing to do, it reads every 10 seconds, so the charts are coarser for that time.
The three small bars at the top right of every page show the same now (processor, memory, graphics); click them to
open Monitor. They turn red while an alert is up.

## What it shows

- **Processor**: the share of all cores in use, with the temperature and load where the system gives them, and
  **Fusion**'s own share (Fusion and every program it started).
- **Memory**: what's in use out of the machine's, Fusion's part, and swap when it's used.
- **Graphics**:
  - **Apple Silicon** (M1 and later): the GPU that Metal uses, and so PyTorch's MPS: how busy it is, its clock, power
    and temperature, and the memory it uses. Apple's GPU shares the machine's memory, so its memory is part of
    "Memory in use" and its total is the machine's.
  - **NVIDIA** (Linux or Windows, CUDA): how busy, memory, temperature and power. A machine with several cards lists
    each one under **Each graphics card**.
  - No graphics found: the charts show the processor and memory only.
- **Each core now**: one bar per core.
- **Busiest programs now**: the six busiest programs, with Fusion's marked.

Nothing has to be installed: Fusion reads Apple's GPU itself (no `sudo`, no powermetrics), and NVIDIA's through
`nvidia-smi`, which comes with NVIDIA's driver.

Fusion reads these itself too: when other programs need the computer, its background work slows down, then waits. See
[When this computer is busy](busy-computer.md).

## Your other machines

When you have nodes (**Settings › Your machines**) or rented machines, Monitor has a **Machine** list. **Every machine**
shows each one now; pick one for its charts, cores, busiest programs and cards. Their readings come over the node
link every 4 seconds while Monitor is open. A node on an older Fusion says so: update it to see its charts.

## Limits and alerts

Under **Limits**, set a share for **Processor**, **Memory**, **Graphics** and **Graphics memory**, and how long a
reading has to stay over it (**For at least**, in seconds). 0 turns a limit off. Press **Save limits**.

When a reading stays over its limit for that long, a pop-up says so ("Memory has been at 93% for 1 minute (the limit
is 90%).") and it's listed under **Alerts**, with the time it came back under. It's raised once until the reading
falls 5 points under the limit.

To start with, Memory and Graphics memory are at 90% for 60 seconds, and Processor and Graphics are off, since they're
busy on purpose while work runs. **Alerts** off turns them all off. The limits are kept in `monitor.json` in Fusion's
home.

## For developers

- `GET /api/monitor?since=<t>`: the readings after `t` (seconds since 1970), the alerts and the limits.
- `PUT /api/monitor/limits` with `{on, cpu, memory, gpu, gpu_memory, seconds}`.
- `GET /api/monitor/nodes`: each node's latest reading and history (`since.<node id>=<t>` for only the new ones).
- Each reading is also on the event stream (`/api/events`) as `{"type": "monitor", "sample": …}`, and each alert as
  `{"type": "monitor.alert", "alert": …}`.
- The readings stay in memory only: nothing is written to disk but the limits.
