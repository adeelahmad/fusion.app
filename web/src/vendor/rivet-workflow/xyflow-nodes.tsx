// Adapted from Rivet (https://github.com/rivet-dev/rivet), Apache License 2.0, Copyright Rivet Gaming, Inc.
// frontend/src/components/actors/workflow/xyflow-nodes.tsx at fc23024b3ff7ee303ae757fe1c9b9760f87a0069.
// Changed for Fusion: Tailwind classes and Rivet's icon set replaced by Fusion's CSS (vendor/rivet-workflow/rivet.css)
// and small inline glyphs; the node data, sizes and colours are Rivet's. See NOTICE.md.
import {Handle, type Node, type NodeProps, NodeToolbar, Position} from '@xyflow/react';
import {useState} from 'react';
import type {EntryKindType, EntryStatus} from './workflow-types';

// Extended type for meta nodes
type MetaExtendedEntryType = EntryKindType | 'input' | 'output' | 'try';

const ICON: Record<MetaExtendedEntryType, string> = {
  step: '#3b82f6',
  loop: '#a855f7',
  sleep: '#f59e0b',
  message: '#10b981',
  rollback_checkpoint: '#ec4899',
  join: '#06b6d4',
  race: '#ec4899',
  try: '#14b8a6',
  removed: '#71717a',
  version_check: '#6366f1',
  input: '#22c55e',
  output: '#22c55e'
};

// Type colors - matching Rivet's workflow visualizer design
export const TYPE_COLORS = Object.fromEntries(
  Object.entries(ICON).map(([k, icon]) => [k, {bg: 'var(--fu-surface)', border: 'var(--fu-line)', icon, iconBg: `${icon}15`}])
) as Record<MetaExtendedEntryType, {bg: string; border: string; icon: string; iconBg: string}>;

const GLYPH: Record<MetaExtendedEntryType, string> = {
  step: '▶',
  loop: '↻',
  sleep: '◷',
  message: '✉',
  rollback_checkpoint: '⚑',
  join: '⑂',
  race: '⚡',
  try: '▤',
  removed: '✕',
  version_check: '#',
  input: '↓',
  output: '↑'
};

export function TypeIcon({type, size = 14}: {type: MetaExtendedEntryType; size?: number}) {
  return <span aria-hidden className="rv-glyph" style={{color: TYPE_COLORS[type]?.icon, fontSize: size}}>{GLYPH[type] || '●'}</span>;
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms}ms`;
  if (ms < 60000) return `${(ms / 1000).toFixed(1)}s`;
  if (ms < 3600000) return `${(ms / 60000).toFixed(1)}m`;
  return `${(ms / 3600000).toFixed(1)}h`;
}

export function statusColor(status: EntryStatus): string {
  switch (status) {
    case 'completed':
      return '#22c55e';
    case 'failed':
      return '#ef4444';
    case 'running':
      return '#3b82f6';
    case 'retrying':
      return '#f59e0b';
    default:
      return '#71717a';
  }
}

export interface WorkflowNodeData {
  [key: string]: unknown;
  label: string;
  summary: string;
  entryType: MetaExtendedEntryType;
  status: EntryStatus;
  handledFailure?: boolean;
  duration?: number;
  retryCount?: number;
  error?: string;
  /** Full key path for display in the detail panel. */
  nodeKey?: string;
  /** Epoch ms when this entry started. */
  startedAt?: number;
  /** Epoch ms when this entry completed. */
  completedAt?: number;
  /** Raw entry data for the object inspector. */
  rawData?: unknown;
  entryId?: string;
  onReplayStep?: (entryId: string) => void;
}

export type WorkflowNodeType = Node<WorkflowNodeData, 'workflow'>;

export const NODE_WIDTH = 200;
export const NODE_HEIGHT = 52;
export const LOOP_HEADER_HEIGHT = 40;
export const LOOP_PADDING_X = 16;
export const LOOP_PADDING_BOTTOM = 16;

const hidden = {background: 'transparent', border: 0, width: 0, height: 0, minWidth: 0, minHeight: 0};

function Handles({target = true, source = true}: {target?: boolean; source?: boolean}) {
  return (
    <>
      {target && <Handle type="target" position={Position.Top} style={hidden} />}
      {source && <Handle type="source" position={Position.Bottom} style={hidden} />}
    </>
  );
}

export function WorkflowNode({data, selected}: NodeProps<WorkflowNodeType>) {
  const colors = TYPE_COLORS[data.entryType];
  const isFailed = data.status === 'failed';
  const isHandledFailure = Boolean(data.handledFailure);
  const busy = data.status === 'running' || data.status === 'retrying';
  const [hovered, setHovered] = useState(false);
  const accent = isHandledFailure ? '#f59e0b' : isFailed ? '#ef4444' : '#f59e0b';
  return (
    <div className="rv-node" style={{width: NODE_WIDTH, height: NODE_HEIGHT}}
      onPointerEnter={() => setHovered(true)} onPointerLeave={() => setHovered(false)}>
      <div className="rv-card" data-failed={isFailed || undefined} data-status={data.status}
        style={{backgroundColor: colors.bg, borderColor: selected ? 'var(--fu-ink-2)' : isHandledFailure ? '#f59e0b' : isFailed ? '#ef4444' : colors.border}}>
        <NodeToolbar isVisible={hovered} position={Position.Top} offset={8} className="rv-tip">
          <div className="rv-tip-title">{data.label}</div>
          <div className="rv-muted">
            <TypeIcon type={data.entryType} size={10} /> {data.summary} · <span style={{color: statusColor(data.status)}}>{data.status}</span>
          </div>
          {isHandledFailure && <div style={{color: '#f59e0b'}}>Handled failure</div>}
          {data.duration !== undefined && <div className="rv-muted">{`Took ${formatDuration(data.duration)}`}</div>}
          {data.retryCount != null && data.retryCount > 0 && <div style={{color: '#f59e0b'}}>{`Tries: ${data.retryCount + 1}`}</div>}
          {data.error && <div style={{color: '#ef4444'}}>{data.error}</div>}
        </NodeToolbar>
        {data.retryCount != null && data.retryCount > 0 && (
          <div className="rv-badge" style={{right: 4, borderColor: accent, color: accent}}>{`x${data.retryCount + 1}`}</div>
        )}
        {isHandledFailure && <div className="rv-badge" style={{left: 4, borderColor: '#f59e0b', color: '#f59e0b'}}>handled</div>}
        <div className="rv-iconbox" style={{backgroundColor: colors.iconBg, border: `1px solid ${colors.icon}4d`}}>
          <TypeIcon type={data.entryType} size={14} />
        </div>
        <div className="rv-text">
          <div className="rv-label">{data.label.length > 22 ? `${data.label.slice(0, 22)}…` : data.label}</div>
          <div className="rv-summary">{data.summary}</div>
        </div>
        {data.duration !== undefined && !data.retryCount && !busy && (
          <span className="rv-duration" style={{right: isFailed ? 44 : 12}}>{formatDuration(data.duration)}</span>
        )}
        {busy && <span className="rv-spin" aria-label="Running" />}
        {isFailed && <span className="rv-failmark" aria-label="Failed">!</span>}
      </div>
      <Handles />
    </div>
  );
}

export interface LoopGroupNodeData {
  [key: string]: unknown;
  label: string;
  summary: string;
}

export type LoopGroupNodeType = Node<LoopGroupNodeData, 'loopGroup'>;

function Group({accent, type, label, summary}: {accent: string; type: MetaExtendedEntryType; label: string; summary?: string}) {
  return (
    <div className="rv-group" style={{border: `1px dashed ${accent}66`, backgroundColor: `${accent}08`}}>
      <div className="rv-grouphead" style={{height: LOOP_HEADER_HEIGHT}}>
        <div className="rv-iconbox rv-iconbox-s" style={{backgroundColor: `${accent}15`, border: `1px solid ${accent}4d`}}>
          <TypeIcon type={type} size={11} />
        </div>
        <span className="rv-label">{label}</span>
        {summary && <span className="rv-summary">{summary}</span>}
      </div>
      <Handles />
    </div>
  );
}

export function LoopGroupNode({data}: NodeProps<LoopGroupNodeType>) {
  return <Group accent={TYPE_COLORS.loop.icon} type="loop" label={data.label} summary={data.summary} />;
}

export interface TryGroupNodeData {
  [key: string]: unknown;
  label: string;
  summary: string;
  handledFailureCount?: number;
}

export type TryGroupNodeType = Node<TryGroupNodeData, 'tryGroup'>;

export function TryGroupNode({data}: NodeProps<TryGroupNodeType>) {
  const accent = data.handledFailureCount && data.handledFailureCount > 0 ? '#f59e0b' : TYPE_COLORS.try.icon;
  return <Group accent={accent} type="try" label={data.label} summary={data.summary} />;
}

export interface BranchGroupNodeData {
  [key: string]: unknown;
  label: string;
  entryType: 'join' | 'race';
  branchStatus: 'pending' | 'running' | 'completed' | 'failed' | 'cancelled';
}

export type BranchGroupNodeType = Node<BranchGroupNodeData, 'branchGroup'>;

export function BranchGroupNode({data}: NodeProps<BranchGroupNodeType>) {
  const isFailed = data.branchStatus === 'failed' || data.branchStatus === 'cancelled';
  const accent = isFailed ? '#ef4444' : data.branchStatus === 'completed' ? '#22c55e' : TYPE_COLORS[data.entryType].icon;
  return <Group accent={accent} type={data.entryType} label={data.label} />;
}

// ─── Termination node (X) for failed/cancelled branches ──────

export const TERMINATION_NODE_SIZE = 28;

export interface TerminationNodeData {
  [key: string]: unknown;
}

export type TerminationNodeType = Node<TerminationNodeData, 'termination'>;

export function TerminationNode(_props: NodeProps<TerminationNodeType>) {
  return (
    <div className="rv-term" style={{width: TERMINATION_NODE_SIZE, height: TERMINATION_NODE_SIZE}}>
      ✕
      <Handles source={false} />
    </div>
  );
}

export const workflowNodeTypes = {
  workflow: WorkflowNode,
  loopGroup: LoopGroupNode,
  tryGroup: TryGroupNode,
  branchGroup: BranchGroupNode,
  termination: TerminationNode
};
