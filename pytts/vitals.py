"""System vitals while a batch runs: CPU, load, RAM, swap, disk, our process tree, GPU and thermals.

  NVIDIA        nvidia-smi: utilisation, memory, temperature, power
  Apple Silicon actop (IOReport + SMC + NSProcessInfo, no sudo), sampled in a background thread: P/E-cluster
                and GPU clocks against their ceilings, utilisation, die temperatures, CPU/GPU/ANE/package
                power, DRAM bandwidth (GB/s and % of the chip's peak), fans, macOS thermal pressure, and a
                throttle verdict per domain (busy + held below 90% of max clock + hot, for 2 samples in a
                row: actop's own rule). Without actop: thermal pressure via NSProcessInfo, GPU via ioreg.
  Linux         /sys/class/thermal temperatures

A hot die alone isn't throttling: Apple Silicon runs near 100 °C under sustained load by design.
Throttling is the clock dropping under load, which is what the verdict looks for.
"""

import asyncio
import os
import platform
import re
import shutil
import sys
import threading
import time
from typing import Any, Dict, Optional

THROTTLE_FREQ_PCT = 90   # actop's default: a busy, hot domain held below this % of its max clock
THROTTLE_SUSTAIN = 2     # samples in a row before it counts


async def _cmd(*args: str, timeout: float = 3.0) -> Optional[str]:
    if not shutil.which(args[0]):
        return None
    try:
        proc = await asyncio.create_subprocess_exec(*args, stdout=asyncio.subprocess.PIPE,
                                                    stderr=asyncio.subprocess.DEVNULL, start_new_session=True)
        out, _ = await asyncio.wait_for(proc.communicate(), timeout)
        return out.decode(errors="replace") if proc.returncode == 0 else None
    except (OSError, asyncio.TimeoutError):
        try:
            proc.kill()
        except Exception:
            pass
        return None


_LIBPROC = None


def footprint(pid: int, exact: bool = False) -> Optional[int]:
    """Bytes a process really holds, like Activity Monitor's "Memory" column. macOS: phys_footprint
    (includes GPU/MPS buffers and compressed pages, which RSS misses); elsewhere RSS, or USS when
    exact (slower: it reads the whole memory map)."""
    global _LIBPROC
    if sys.platform == "darwin":
        try:
            import ctypes
            if _LIBPROC is None:
                _LIBPROC = ctypes.CDLL("/usr/lib/libproc.dylib")
            buf = ctypes.create_string_buffer(256)
            if _LIBPROC.proc_pid_rusage(int(pid), 0, buf) == 0:  # RUSAGE_INFO_V0
                return int.from_bytes(buf.raw[72:80], "little")  # ri_phys_footprint
        except Exception:
            pass
    try:
        import psutil
        proc = psutil.Process(pid)
        if exact:
            try:
                return int(proc.memory_full_info().uss)
            except (psutil.AccessDenied, AttributeError):
                pass
        return int(proc.memory_info().rss)
    except Exception:
        return None


_THERMAL_STATES = {0: "nominal", 1: "fair", 2: "serious", 3: "critical"}


def macos_thermal_state() -> Optional[str]:
    """macOS's own thermal pressure (NSProcessInfo.thermalState) through the ObjC runtime: no sudo,
    no PyObjC. nominal / fair / serious / critical."""
    try:
        import ctypes
        objc = ctypes.cdll.LoadLibrary("/usr/lib/libobjc.A.dylib")
        ctypes.cdll.LoadLibrary("/System/Library/Frameworks/Foundation.framework/Foundation")
        objc.objc_getClass.restype = ctypes.c_void_p
        objc.objc_getClass.argtypes = [ctypes.c_char_p]
        objc.sel_registerName.restype = ctypes.c_void_p
        objc.sel_registerName.argtypes = [ctypes.c_char_p]
        send = ctypes.cast(objc.objc_msgSend, ctypes.c_void_p).value
        send_obj = ctypes.CFUNCTYPE(ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p)(send)
        send_long = ctypes.CFUNCTYPE(ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p)(send)
        info = send_obj(objc.objc_getClass(b"NSProcessInfo"), objc.sel_registerName(b"processInfo"))
        return _THERMAL_STATES.get(int(send_long(info, objc.sel_registerName(b"thermalState"))))
    except Exception:
        return None


class AppleSilicon:
    """Apple Silicon SoC metrics from actop, sampled in a daemon thread (actop blocks per sample)."""

    def __init__(self, interval: float = 2.0):
        self.interval = interval
        self.latest: Dict[str, Any] = {}
        self.error = ""
        self.hits = {"cpu": 0, "gpu": 0}
        self.thread = threading.Thread(target=self._loop, name="pytts-soc", daemon=True)
        self.thread.start()

    def _loop(self) -> None:
        try:
            from actop.analytics import domain_throttling
            from actop.api import Monitor
            from actop.utils import get_soc_info
            monitor = Monitor(interval_s=self.interval)
            peak = float(get_soc_info().get("max_mem_bw") or 0.0)
        except Exception as e:
            self.error = f"{type(e).__name__}: {e}"
            return
        while True:
            try:
                snap = monitor.get_snapshot()
                self.latest = self._convert(snap, peak, domain_throttling)
            except Exception as e:  # keep the last good reading; try again
                self.error = f"{type(e).__name__}: {e}"
                time.sleep(5)

    def _convert(self, s, peak: float, throttling) -> Dict[str, Any]:
        state = str(s.thermal_state or "Unknown")
        verdict = {}
        for dom, util, freq, top, temp in (("cpu", s.pcpu_util_pct, s.pcpu_freq_mhz, s.pcpu_max_freq_mhz, s.cpu_temp_c),
                                           ("gpu", s.gpu_util_pct, s.gpu_freq_mhz, s.gpu_max_freq_mhz, s.gpu_temp_c)):
            hot_slow_busy = throttling(util, freq, top, temp, state, freq_percent=THROTTLE_FREQ_PCT)
            self.hits[dom] = self.hits[dom] + 1 if hot_slow_busy else 0
            verdict[dom] = self.hits[dom] >= THROTTLE_SUSTAIN
        d: Dict[str, Any] = {
            "gpu": "Apple GPU", "soc": "actop", "thermal": state.lower(),
            "pcpu_pct": round(s.pcpu_util_pct), "ecpu_pct": round(s.ecpu_util_pct), "gpu_pct": round(s.gpu_util_pct),
            "pcpu_mhz": int(s.pcpu_freq_mhz), "pcpu_max_mhz": int(s.pcpu_max_freq_mhz),
            "ecpu_mhz": int(s.ecpu_freq_mhz), "ecpu_max_mhz": int(s.ecpu_max_freq_mhz),
            "gpu_mhz": int(s.gpu_freq_mhz), "gpu_max_mhz": int(s.gpu_max_freq_mhz),
            "cpu_w": round(s.cpu_watts, 1), "gpu_w": round(s.gpu_watts, 1), "ane_w": round(s.ane_watts, 1),
            "pkg_w": round(s.package_watts, 1),
            "cpu_throttle": verdict["cpu"], "gpu_throttle": verdict["gpu"],
            "throttle": "+".join(k.upper() for k, v in verdict.items() if v)}
        if s.cpu_temp_c:
            d["cpu_temp_c"] = round(s.cpu_temp_c, 1)
        if s.gpu_temp_c:
            d["gpu_temp_c"] = round(s.gpu_temp_c, 1)
        if s.bandwidth_available:
            d["mem_bw_gbps"] = round(s.bandwidth_gbps, 1)
            if peak:
                d["mem_bw_peak_gbps"] = peak
                d["mem_bw_pct"] = round(100 * s.bandwidth_gbps / peak)
        if getattr(s, "fan_available", False) and s.fan_rpms:
            d["fan_rpm"] = int(max(s.fan_rpms))
        return d


class Vitals:
    def __init__(self, tmpdir: str):
        self.tmpdir = tmpdir
        self.last: Dict[str, Any] = {}
        self.soc: Optional[AppleSilicon] = None
        if sys.platform == "darwin" and platform.machine() == "arm64":
            try:
                import importlib.util
                if importlib.util.find_spec("actop"):
                    self.soc = AppleSilicon()
            except Exception:
                self.soc = None
        try:
            import psutil
            self.psutil = psutil
            psutil.cpu_percent(None)  # prime the counter
            self.me = psutil.Process()
        except ImportError:
            self.psutil = None
            self.me = None

    async def sample(self) -> Dict[str, Any]:
        d: Dict[str, Any] = {"t": round(time.time(), 1)}
        ps = self.psutil
        if ps:
            d["cpu_pct"] = ps.cpu_percent(None)
            vm = ps.virtual_memory()
            d["ram_used_gb"], d["ram_total_gb"] = round((vm.total - vm.available) / 1e9, 1), round(vm.total / 1e9, 1)
            d["swap_used_gb"] = round(ps.swap_memory().used / 1e9, 1)
            try:
                tree = [self.me] + self.me.children(recursive=True)
                d["procs"] = len(tree)
                sizes = [footprint(p.pid) or 0 for p in tree]
                d["rss_gb"] = round(sum(sizes) / 1e9, 2)        # pytts and its children, real footprint
                d["max_proc_gb"] = round(max(sizes, default=0) / 1e9, 2)
            except (ps.Error, OSError):
                pass
        try:
            d["load1"] = round(os.getloadavg()[0], 2)
        except OSError:
            pass
        try:
            d["tmp_free_gb"] = round(shutil.disk_usage(self.tmpdir).free / 1e9, 1)
        except OSError:
            pass
        d.update(await self.gpu())
        d.update(await self.thermal())
        if self.soc is not None and self.soc.latest:
            d.update(self.soc.latest)  # better clocks / utilisation / thermal readings than the fallbacks
        self.last = d
        return d

    async def gpu(self) -> Dict[str, Any]:
        out = await _cmd("nvidia-smi", "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu,"
                         "power.draw", "--format=csv,noheader,nounits")
        if out:
            rows = [r.split(", ") for r in out.strip().splitlines() if r.strip()]
            if rows:
                r = rows[0]

                def f(i):
                    try:
                        return float(r[i])
                    except (IndexError, ValueError):
                        return None
                return {"gpu": r[0], "gpu_pct": f(1), "gpu_mem_gb": round((f(2) or 0) / 1024, 1),
                        "gpu_mem_total_gb": round((f(3) or 0) / 1024, 1), "gpu_temp_c": f(4), "gpu_watts": f(5),
                        "gpus": len(rows)}
        if sys.platform == "darwin":
            out = await _cmd("ioreg", "-r", "-d", "1", "-w", "0", "-c", "IOAccelerator")
            if out:
                d: Dict[str, Any] = {"gpu": "Apple GPU"}
                m = re.search(r'"Device Utilization %"=(\d+)', out)
                if m:
                    d["gpu_pct"] = float(m[1])
                m = re.search(r'"In use system memory"=(\d+)', out)
                if m:
                    d["gpu_mem_gb"] = round(int(m[1]) / 1e9, 1)
                m = re.search(r'"model"\s*=\s*"([^"]+)"', out) or re.search(r'"IOGLBundleName"\s*=\s*"([^"]+)"', out)
                if m:
                    d["gpu"] = m[1]
                return d
        return {}

    async def thermal(self) -> Dict[str, Any]:
        if sys.platform == "darwin":
            if self.soc is not None and self.soc.latest:
                return {}
            d: Dict[str, Any] = {}
            state = macos_thermal_state()  # Apple Silicon and Intel: macOS's thermal pressure
            if state:
                d["thermal"] = state
            if platform.machine() != "arm64":  # Intel Macs also report the CPU speed limit
                out = await _cmd("pmset", "-g", "therm")
                m = re.search(r"CPU_Speed_Limit\s*=\s*(\d+)", out or "")
                if m:
                    d["cpu_speed_limit"] = int(m[1])
                    if int(m[1]) < 100:
                        d["throttle"] = "CPU"
            return d
        elif os.path.isdir("/sys/class/thermal"):
            temps = []
            for zone in os.listdir("/sys/class/thermal"):
                try:
                    with open(f"/sys/class/thermal/{zone}/temp") as f:
                        temps.append(int(f.read().strip()) / 1000)
                except (OSError, ValueError):
                    pass
            if temps:
                return {"cpu_temp_c": round(max(temps), 1)}
        return {}


def _ghz(mhz, top) -> str:
    if not mhz:
        return ""
    return f" {mhz / 1000:.2f}" + (f"/{top / 1000:.2f}" if top else "") + " GHz"


def summary_line(v: Dict[str, Any]) -> str:
    parts = []
    if "cpu_pct" in v:
        cpu = f"CPU {v['cpu_pct']:.0f}%"
        if v.get("pcpu_mhz"):
            cpu += f" · P{_ghz(v['pcpu_mhz'], v.get('pcpu_max_mhz'))}"
        if v.get("cpu_temp_c"):
            cpu += f" {v['cpu_temp_c']:.0f}°C"
        parts.append(cpu)
    if "load1" in v:
        parts.append(f"load {v['load1']:.1f}")
    if "ram_used_gb" in v:
        parts.append(f"RAM {v['ram_used_gb']}/{v['ram_total_gb']} GB")
    if v.get("swap_used_gb"):
        parts.append(f"swap {v['swap_used_gb']} GB")
    if "gpu_pct" in v:
        gpu = f"GPU {v['gpu_pct']:.0f}%" + _ghz(v.get("gpu_mhz"), v.get("gpu_max_mhz"))
        if v.get("gpu_temp_c"):
            gpu += f" {v['gpu_temp_c']:.0f}°C"
        parts.append(gpu)
    if v.get("gpu_mem_gb") is not None and "gpu" in v:
        parts.append(f"GPU mem {v['gpu_mem_gb']}" + (f"/{v['gpu_mem_total_gb']}" if v.get("gpu_mem_total_gb") else "") + " GB")
    if v.get("mem_bw_gbps") is not None:
        parts.append(f"DRAM {v['mem_bw_gbps']:.0f} GB/s" + (f" ({v['mem_bw_pct']}%)" if "mem_bw_pct" in v else ""))
    if v.get("pkg_w"):
        parts.append(f"{v['pkg_w']:.0f} W")
    if v.get("fan_rpm"):
        parts.append(f"fan {v['fan_rpm']} rpm")
    if "thermal" in v:
        parts.append(f"thermal {v['thermal']}")
    if v.get("throttle"):
        parts.append(f"THROTTLING {v['throttle']}")
    if v.get("cpu_temp_c") and not v.get("pcpu_mhz") and "cpu_pct" not in v:
        parts.append(f"CPU {v['cpu_temp_c']:.0f}°C")
    if "rss_gb" in v:
        parts.append(f"pytts {v['rss_gb']} GB/{v.get('procs', '?')} procs")
    if "tmp_free_gb" in v:
        parts.append(f"tmp {v['tmp_free_gb']} GB free")
    return " · ".join(parts)
