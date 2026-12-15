// Live monitoring: this machine's readings (processor, memory, graphics), from GET /api/monitor once and then from
// the event stream ({type: 'monitor'}), a reading every 2 seconds. One store, shared by the header's meter and the
// Monitor page, so both show the same numbers and only one load happens.
import {useEffect, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get} from './api';
import {useEvents} from './events';

export interface Proc {pid: number; name: string; cpu_pct: number; mem_gb: number; fusion: boolean}
export interface Card {index: number; name: string; pct?: number; mem_gb?: number; mem_total_gb?: number; temp_c?: number; watts?: number}
export interface Sample {
  t: number;
  cpu_pct?: number;
  mem_pct?: number;
  ram_used_gb?: number;
  ram_total_gb?: number;
  swap_used_gb?: number;
  swap_total_gb?: number;
  load1?: number;
  gpu?: string;
  gpu_kind?: '' | 'apple' | 'nvidia' | 'other';
  gpu_shared?: boolean;
  gpu_pct?: number | null;
  gpu_mem_gb?: number | null;
  gpu_mem_total_gb?: number;
  gpu_mem_pct?: number;
  gpu_temp_c?: number | null;
  gpu_watts?: number | null;
  gpu_mhz?: number;
  gpu_max_mhz?: number;
  cpu_temp_c?: number;
  pkg_w?: number;
  ane_w?: number;
  thermal?: string;
  throttle?: string;
  rss_gb?: number;
  fusion_cpu_pct?: number;
  cores?: number[];
  top?: Proc[];
  gpus?: Card[];
  alerts_up?: number;
}
export interface Alert {id: number; t: number; metric: string; value: number; limit: number; text: string; ended: number | null}
export interface Limits {on: boolean; cpu: number; memory: number; gpu: number; gpu_memory: number; seconds: number}
export interface MonitorView {every: number; keep: number; name: string; latest: Sample | null; history: Sample[]; alerts: Alert[]; limits: Limits}

let view: MonitorView | null = null;
let loading: Promise<void> | null = null;
let failed: string | null = null;
const listeners = new Set<() => void>();
const tell = () => listeners.forEach(f => f());

function load() {
  if (loading) {
    return loading;
  }
  loading = get<MonitorView>('/api/monitor').then(v => {
    view = v;
    failed = null;
    tell();
  }).catch(e => {
    failed = e.message;
    loading = null; // try again next time someone looks
    tell();
  });
  return loading;
}

/** A reading from the event stream: kept (the last `keep`), the latest replaced. */
function heard(ev: any) {
  if (!view) {
    return;
  }
  if (ev?.type === 'monitor' && ev.sample) {
    let s: Sample = ev.sample;
    if (view.latest && view.latest.t >= s.t) {
      return; // already kept (each listener hears every reading)
    }
    let slim = {...s};
    delete slim.top;
    delete slim.cores;
    delete slim.gpus;
    let history = [...view.history, slim];
    if (history.length > view.keep) {
      history = history.slice(history.length - view.keep);
    }
    view = {...view, latest: s, history};
    tell();
  } else if (ev?.type === 'monitor.alert' && ev.alert && !view.alerts.some(a => a.id === ev.alert.id && a.t === ev.alert.t)) {
    view = {...view, alerts: [ev.alert, ...view.alerts].slice(0, 50)};
    ToastQueue.negative(ev.alert.text, {timeout: 10000});
    tell();
  }
}

export function setLimits(limits: Limits) {
  if (view) {
    view = {...view, limits};
    tell();
  }
}

/** This machine's monitor view, live. */
export function useMonitor(): {view: MonitorView | null; error: string | null} {
  let [, setTick] = useState(0);
  useEffect(() => {
    let f = () => setTick(n => n + 1);
    listeners.add(f);
    load();
    return () => {
      listeners.delete(f);
    };
  }, []);
  useEvents(heard);
  return {view, error: failed};
}

/** "34%", or an en dash when there's no reading. */
export function pct(v: number | null | undefined) {
  return typeof v === 'number' ? `${Math.round(v)}%` : '–';
}

export function gb(v: number | null | undefined) {
  return typeof v === 'number' ? `${v >= 100 ? Math.round(v) : v.toFixed(1)} GB` : '–';
}

/** What the graphics is, in words: Apple's through Metal (which PyTorch's MPS uses), NVIDIA's through CUDA. */
export function gpuName(s: Sample | null | undefined) {
  if (!s?.gpu) {
    return 'No graphics found';
  }
  if (s.gpu_kind === 'apple') {
    return `${s.gpu} (Metal, MPS)`;
  }
  if (s.gpu_kind === 'nvidia') {
    return `${s.gpu} (CUDA)`;
  }
  return s.gpu;
}
