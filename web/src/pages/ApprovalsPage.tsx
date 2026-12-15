// Approvals: what flows are waiting on you (the "Ask a person to approve" node), and every answer given before: who
// answered, how (here, Telegram, the API, a timeout) and when. A notification opens this page on the request.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Checkmark from '@react-spectrum/s2/icons/Checkmark';
import Cancel from '@react-spectrum/s2/icons/Cancel';
import {post, useApi} from '../api';
import {ago, dateTime, plural} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Page, PageHeader, Section} from '../components/Page';

export interface Approval {
  id: number;
  state: 'pending' | 'approved' | 'rejected' | 'withdrawn';
  title: string;
  message: string;
  flow: string;
  run: string;
  node: string;
  item: number;
  resource: number;
  resource_name: string | null;
  context: unknown;
  created: number;
  deadline: number | null;
  on_timeout_approve: boolean;
  telegram: boolean;
  answered_at: number | null;
  answered_by: string | null;
  answered_via: string | null;
  note: string | null;
}

type Show = 'pending' | 'all' | 'approved' | 'rejected';

const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 16, borderRadius: 'lg',
  backgroundColor: 'gray-50', borderWidth: 2, borderStyle: 'solid', borderColor: 'transparent'});
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const pre = style({font: 'code-sm', whiteSpace: 'pre-wrap', overflow: 'auto', maxHeight: 240, padding: 8,
  borderRadius: 'default', backgroundColor: 'gray-100', margin: 0});

const VIA: Record<string, string> = {app: 'in the app', telegram: 'in Telegram', api: 'through the API',
  timeout: 'by the timeout', 'run ended': 'when its run ended'};

function stateLight(a: Approval) {
  switch (a.state) {
    case 'pending': return <StatusLight variant="notice">Waiting for you</StatusLight>;
    case 'approved': return <StatusLight variant="positive">Approved</StatusLight>;
    case 'rejected': return <StatusLight variant="negative">Rejected</StatusLight>;
    default: return <StatusLight variant="neutral">Withdrawn</StatusLight>;
  }
}

function contextText(v: unknown) {
  if (v === null || v === undefined || v === '' || v === true) {
    return null;
  }
  return typeof v === 'string' ? v : JSON.stringify(v, null, 2);
}

function ApprovalCard({a, focus, onAnswered}: {a: Approval; focus: boolean; onAnswered: () => void}) {
  let [note, setNote] = useState('');
  let [busy, setBusy] = useState<'' | 'yes' | 'no'>('');
  let answer = async (approve: boolean) => {
    setBusy(approve ? 'yes' : 'no');
    try {
      await post(`/api/approvals/${a.id}/answer`, {approve, note: note.trim() || undefined});
      let mine = a.flow === 'assistant';
      ToastQueue.positive(approve ? (mine ? 'Allowed: the assistant goes on' : 'Approved: the flow goes on')
        : (mine ? 'Not allowed: the assistant won’t do it' : 'Rejected: the flow takes its rejected branch'),
        {timeout: 4000});
      onAnswered();
    } catch (e: any) {
      ToastQueue.negative(e.message);
      onAnswered();
    } finally {
      setBusy('');
    }
  };
  let ctx = contextText(a.context);
  return (
    <div id={`approval-${a.id}`} className={card} style={focus ? {borderColor: 'var(--fu-accent, #2680eb)'} : undefined}>
      <div className={row}>
        {stateLight(a)}
        <span className={style({font: 'title'})}>{a.title}</span>
      </div>
      {a.message && <Text>{a.message}</Text>}
      <div className={row}>
        {a.flow === 'assistant'
          ? <span>From the assistant (✦ Assistant, bottom right): approve allows it once</span>
          : <span>Flow <a href={`/flows/${encodeURIComponent(a.flow)}`} onClick={e => { e.preventDefault(); navigate(`/flows/${encodeURIComponent(a.flow)}`); }}>{a.flow}</a></span>}
        {a.resource > 0 && (
          <span>· File <a href={`/resource/x${a.resource}`} onClick={e => { e.preventDefault(); navigate(`/resource/x${a.resource}`); }}>{a.resource_name || `x${a.resource}`}</a></span>
        )}
        <span>· Asked {ago(a.created)}</span>
        {a.state === 'pending' && a.deadline && (
          <span>· {a.on_timeout_approve ? 'Approved' : 'Rejected'} by itself at {dateTime(a.deadline)} if nobody answers</span>
        )}
      </div>
      {ctx && <pre className={pre}>{ctx}</pre>}
      {a.state === 'pending' ? (
        <form className={row} onSubmit={e => { e.preventDefault(); answer(true); }}>
          <TextField aria-label="Note" placeholder="A note with your answer (optional)" value={note} onChange={setNote}
            autoFocus={focus} styles={style({flexGrow: 1, minWidth: 200})} />
          <Button variant="accent" type="submit" isPending={busy === 'yes'} isDisabled={!!busy}>
            <Checkmark /><Text>Approve</Text>
          </Button>
          <Button variant="negative" fillStyle="outline" isPending={busy === 'no'} isDisabled={!!busy}
            onPress={() => answer(false)}>
            <Cancel /><Text>Reject</Text>
          </Button>
        </form>
      ) : (
        <Text>
          {a.state === 'withdrawn'
            ? `Withdrawn ${ago(a.answered_at)}: its run ended before anyone answered.`
            : `${a.state === 'approved' ? 'Approved' : 'Rejected'} by ${a.answered_by || 'someone'} ${VIA[a.answered_via || ''] || ''} ${ago(a.answered_at)} (${dateTime(a.answered_at)}).`}
          {a.note ? ` Note: ${a.note}` : ''}
        </Text>
      )}
    </div>
  );
}

export default function ApprovalsPage() {
  let params = new URLSearchParams(window.location.search);
  let focusId = Number(params.get('id')) || null;
  let [show, setShow] = useState<Show>(focusId ? 'all' : 'pending');
  let res = useApi<{approvals: Approval[]; pending: number}>(`/api/approvals?state=${show}&limit=500`);
  // a request answered in Telegram (or decided by its timeout) shows here without a reload
  useEffect(() => {
    let t = window.setInterval(() => res.reload(), 10000);
    return () => window.clearInterval(t);
  }, [res.reload]);
  useEffect(() => {
    if (focusId && res.data) {
      document.getElementById(`approval-${focusId}`)?.scrollIntoView({block: 'center'});
    }
  }, [focusId, !!res.data]);
  let list = res.data?.approvals || [];
  return (
    <Page width="reading">
      <PageHeader title="Approvals"
        description={res.data
          ? `${plural(res.data.pending, 'request')} waiting for you. Flows ask here (and in Telegram when the bot is linked) at their "Ask a person to approve" step.`
          : undefined}
        actions={
          <SegmentedControl aria-label="Show" selectedKey={show} onSelectionChange={k => setShow(k as Show)}>
            <SegmentedControlItem id="pending">Waiting</SegmentedControlItem>
            <SegmentedControlItem id="approved">Approved</SegmentedControlItem>
            <SegmentedControlItem id="rejected">Rejected</SegmentedControlItem>
            <SegmentedControlItem id="all">All</SegmentedControlItem>
          </SegmentedControl>
        } />
      <ErrorNote error={res.error} onRetry={res.reload} />
      <Section label="Requests">
        {list.length ? (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            {list.map(a => <ApprovalCard key={a.id} a={a} focus={a.id === focusId} onAnswered={res.reload} />)}
          </div>
        ) : res.data ? (
          <Empty title={show === 'pending' ? 'Nothing waiting for you' : 'No requests yet'}>
            Put "Ask a person to approve" in a flow (Flows, under Control) and its runs stop there until you answer,
            here or in Telegram.
          </Empty>
        ) : null}
      </Section>
    </Page>
  );
}
