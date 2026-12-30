// Settings › Storage (ADR-213): what every feature takes on this computer, as a phone shows its apps. Each has a page:
// its downloads, what it made and what's yours, removing what can be had again, and turning it off or on.
import {ReactNode, useMemo, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, put, useApi} from '../api';
import {ago, plural, size} from '../format';
import {ErrorNote, Loading} from '../components/Page';
import {keep, kept} from '../kept';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {HomePlace, SizeLimit} from '../storage/HomePlace';
import {Asked, BackToStorage, Feature, look, Storage, Tile, Tip} from '../storage/bits';

type Sort = 'size' | 'name' | 'used';
type Ask = {f: Feature; what: 'off' | 'downloads' | 'made'};

/** How many features have a colour of their own in the bar; the others are one. */
const COLOURED = 5;

export default function StoragePage({id}: {id?: string}) {
  let res = useApi<Storage>('/api/storage/features');
  // (sandboxes live outside Fusion's folder, and have a page with everything to do with them)
  let boxes = useApi<{disk: {total_bytes?: number} | null}>('/api/sandboxes').data?.disk?.total_bytes ?? 0;
  let [ask, setAsk] = useState<Ask | null>(null);
  let [busy, setBusy] = useState(false);
  let s = res.data;
  if (id === 'home') {
    return (
      <div className="fu-st">
        <BackToStorage />
        <h1>Place and size limit</h1>
        <HomePlace />
        <SizeLimit />
      </div>
    );
  }
  if (res.error) {
    return <div className="fu-st"><h1>Storage</h1><ErrorNote error={res.error} onRetry={res.reload} /></div>;
  }
  if (!s) {
    return <Loading />;
  }
  let does = async (work: () => Promise<Storage>, said: (d: Storage) => string) => {
    setBusy(true);
    try {
      let d = await work();
      res.setData(d);
      if (d.gone?.left) {
        ToastQueue.info(`${plural(d.gone.left, 'file')} couldn’t be deleted because something has them open. Try again after restarting Fusion.`);
      } else {
        ToastQueue.positive(said(d), {timeout: 4000});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let at = (f: Feature) => `/api/storage/features/${encodeURIComponent(f.id)}`;
  let turn = (f: Feature, on: boolean, clear = false) => does(async () => {
    let d: Storage = await put(at(f), {on});
    return clear ? await del(`${at(f)}/downloads`) : d;
  }, d => `${f.name} is ${on ? 'on' : 'off'}${d.gone?.bytes ? `. ${size(d.gone.bytes)} freed` : ''}`);
  let remove = (f: Feature, what: 'downloads' | 'made') => does(() => del(`${at(f)}/${what}`), d => `${size(d.gone?.bytes) || '0 B'} freed`);
  let f = id ? s.features.find(x => x.id === id) : undefined;
  let reply = (a: Asked, yes: boolean) => does(() => post(`/api/storage/asks/${a.id}`, {yes}), d => (yes ? `${size(d.gone?.bytes) || '0 B'} freed` : 'Nothing was removed'));
  let start = (a: Ask) => (a.what === 'off' && a.f.on === false ? turn(a.f, true) : setAsk(a));
  return (
    <div className="fu-st">
      {id && !f ? <><BackToStorage /><h1>Storage</h1><p>There’s no feature called {id}.</p></>
        : f ? <OneFeature f={f} busy={busy} onAsk={start} />
          : <Everything s={s} boxes={boxes} busy={busy} onAsk={start} onReply={reply} />}
      <DialogContainer onDismiss={() => setAsk(null)}>
        {ask && <Sure {...ask} onTurn={clear => turn(ask.f, false, clear)} onRemove={remove} />}
      </DialogContainer>
    </div>
  );
}

/** What happens, before it does. */
function Sure({f, what, onTurn, onRemove}: Ask & {onTurn: (clear: boolean) => void; onRemove: (f: Feature, what: 'downloads' | 'made') => void}) {
  if (what === 'off') {
    let more = f.downloads > 0;
    return (
      <AlertDialog variant="confirmation" title={`Turn off ${f.name}?`} cancelLabel="Cancel"
        primaryActionLabel={more ? `Turn off and free ${size(f.downloads)}` : 'Turn off'} secondaryActionLabel={more ? 'Turn off only' : undefined}
        onPrimaryAction={() => onTurn(more)} onSecondaryAction={() => onTurn(false)}>
        {`${f.off_says}${more ? ' Its downloads can go too: Fusion downloads them again if you turn it back on.' : ''}`}
      </AlertDialog>
    );
  }
  return what === 'downloads' ? (
    <AlertDialog variant="confirmation" title={`Remove ${f.name}’s downloads?`} cancelLabel="Cancel" primaryActionLabel={`Remove ${size(f.downloads)}`}
      onPrimaryAction={() => onRemove(f, 'downloads')}>
      {`These are models, nothing of yours. ${f.on === false ? 'Fusion downloads them again if you turn this on.' : 'Fusion downloads them again the next time you use this, which needs the internet.'}`}
    </AlertDialog>
  ) : (
    <AlertDialog variant="destructive" title={`${MADE[f.id]?.act ?? 'Delete what it made'}?`} cancelLabel="Cancel" primaryActionLabel="Delete"
      onPrimaryAction={() => onRemove(f, 'made')}>
      {f.made_says}
    </AlertDialog>
  );
}

/** What a feature made is called, and deleting it. */
const MADE: Record<string, {name: string; act: string}> = {
  photos: {name: 'Small copies', act: 'Delete small copies'},
  meaning: {name: 'Search index', act: 'Delete the search index'},
  stores: {name: 'Fetched files', act: 'Remove fetched files'},
  working: {name: 'Working copies', act: 'Delete working copies'}
};

function Go({href, plain, off, children, end}: {href: string; plain?: boolean; off?: boolean; children: ReactNode; end?: ReactNode}) {
  return (
    <a className="fu-strow" data-plain={plain || undefined} data-off={off || undefined} href={href} onClick={e => go(e, href)}>
      {children}
      <span className="fu-stsize">{end}<Line name="right" size={18} /></span>
    </a>
  );
}

function lastUsed(f: Feature): string {
  if (f.on === false) {
    return 'Off';
  }
  return f.last_used ? `Last used: ${ago(f.last_used)}` : '';
}

function Everything({s, boxes, busy, onAsk, onReply}: {s: Storage; boxes: number; busy: boolean; onAsk: (a: Ask) => void; onReply: (a: Asked, yes: boolean) => void}) {
  let [sort, setSort] = useState<Sort>(() => (kept('storage.sort') as Sort) || 'size');
  let [q, setQ] = useState('');
  let rows = useMemo(() => {
    let words = q.trim().toLowerCase();
    let by: Record<Sort, (a: Feature, b: Feature) => number> = {
      size: (a, b) => b.bytes - a.bytes,
      name: (a, b) => a.name.localeCompare(b.name),
      used: (a, b) => (b.last_used ?? 0) - (a.last_used ?? 0)
    };
    return s.features.filter(f => !words || `${f.name} ${f.about}`.toLowerCase().includes(words))
      .sort((a, b) => by[sort](a, b) || a.name.localeCompare(b.name));
  }, [s, q, sort]);
  let mine = rows.filter(f => f.id !== 'system');
  let system = rows.find(f => f.id === 'system');
  return (
    <>
      <h1>Storage</h1>
      <Disk s={s} boxes={boxes} />
      {s.asks.length > 0 && (
        <section className="fu-stcard" aria-label="Waiting for your answer">
          <div className="fu-strow"><div><h2>Waiting for your answer</h2></div></div>
          <ul>{s.asks.map(a => {
            let f = s.features.find(x => x.id === a.feature);
            let title = a.what === 'downloads' ? `Remove ${a.name}’s downloads?` : `${MADE[a.feature]?.act ?? `Delete what ${a.name} made`}?`;
            return (
              <li key={a.id}>
                <div className="fu-strow fu-sttip" data-plain>
                  <div><b>{title}</b><small>{`${a.who} asks. ${size(f?.[a.what]) || '0 B'}. ${a.what === 'downloads' ? 'Fusion downloads them again when they’re needed.' : f?.made_says ?? ''}`}</small></div>
                  <button type="button" className="fu-btn fu-sm" disabled={busy} aria-label={`No: ${title}`} onClick={() => onReply(a, false)}>No</button>
                  <button type="button" className="fu-btn fu-sm" disabled={busy} aria-label={`Remove: ${title}`} onClick={() => onReply(a, true)}>Remove</button>
                </div>
              </li>
            );
          })}</ul>
        </section>
      )}
      {s.tips.length > 0 && (
        <section className="fu-stcard" aria-label="Recommendations">
          <div className="fu-strow"><div><h2>Recommendations</h2></div></div>
          <ul>{s.tips.map(t => <li key={t.id}><OneTip t={t} f={s.features.find(f => f.id === t.feature)} busy={busy} onAsk={onAsk} /></li>)}</ul>
        </section>
      )}
      <div className="fu-sttools">
        <label className="fu-stfind"><Line name="search" size={20} />
          <input type="search" placeholder="Search features" aria-label="Search features" value={q} onChange={e => setQ(e.target.value)} />
        </label>
        <span className="fu-stsort">
          <select aria-label="Sort by" value={sort} onChange={e => {
            setSort(e.target.value as Sort);
            keep('storage.sort', e.target.value);
          }}>
            <option value="size">Size</option><option value="name">Name</option><option value="used">Last used</option>
          </select>
          <Line name="down" size={18} />
        </span>
      </div>
      {rows.length ? (
        <section className="fu-stcard" aria-label="Features">
          <ul>
            {mine.map(f => (
              <li key={f.id}>
                <Go href={`/storage/${f.id}`} off={f.on === false} end={<>
                  {f.fetches && !f.downloads && f.on !== false && <span role="img" aria-label="Downloads its models when you use it" title="Downloads its models when you use it"><Line name="download" size={18} /></span>}
                  <span>{f.bytes ? size(f.bytes) : '0 B'}</span>
                </>}>
                  <Tile id={f.id} />
                  <div><b>{f.name}</b>{lastUsed(f) && <small>{lastUsed(f)}</small>}</div>
                </Go>
              </li>
            ))}
            {boxes > 0 && !q && (
              <li><Go href="/sandboxes" end={<span>{size(boxes)}</span>}><Tile id="sandboxes" /><div><b>Sandboxes</b></div></Go></li>
            )}
          </ul>
        </section>
      ) : <p>{`No feature is called “${q.trim()}”.`}</p>}
      {system && (
        <section className="fu-stcard" aria-label="Fusion itself">
          <ul><li><Go href="/storage/system" end={<span>{size(system.bytes)}</span>}><Tile id="system" /><div><b>{system.name}</b></div></Go></li></ul>
        </section>
      )}
      <section className="fu-stcard" aria-label="Where files are kept">
        <ul>
          <li><Go plain href="/storage/home" end={<span>{s.limit ? `${s.total_gb} GB at most` : 'No limit'}</span>}><div><b>Place and size limit</b><small>Move Fusion to another drive, or say how much it may take</small></div></Go></li>
          <li><Go plain href="/storage/places"><div><b>Drives and cloud stores</b><small>Google Drive, S3 and others, and moving older files there</small></div></Go></li>
        </ul>
      </section>
    </>
  );
}

/** The bar: this computer's disk, or Fusion alone when the disk can't be read. */
function Disk({s, boxes}: {s: Storage; boxes: number}) {
  let big = s.features.filter(f => f.bytes > 0).sort((a, b) => b.bytes - a.bytes);
  let shown = big.slice(0, COLOURED);
  let rest = big.slice(COLOURED).reduce((n, f) => n + f.bytes, 0) + boxes;
  let fusion = s.used + boxes;
  let total = s.disk?.total ?? fusion;
  let taken = s.disk ? s.disk.total - s.disk.free : fusion;
  let parts: {name: string; bytes: number; color?: string; cls?: string}[] = [
    ...shown.map(f => ({name: f.name, bytes: f.bytes, color: look(f.id).color})),
    {name: 'Other Fusion', bytes: rest, cls: 'fu-stfusion'},
    {name: 'Everything else', bytes: Math.max(0, taken - fusion), cls: 'fu-stother'}
  ].filter(p => p.bytes > 0);
  return (
    <section className="fu-stcard fu-stdisk" aria-label="This computer">
      <div className="fu-stdiskhead"><h2>This computer</h2><span>{s.disk ? `${size(taken)} of ${size(total)} used` : `${size(fusion)} used`}</span></div>
      <div className="fu-stbar" role="img" aria-label={parts.map(p => `${p.name} ${size(p.bytes)}`).join(', ')}>
        {parts.map(p => <i key={p.name} className={p.cls} style={{width: `${p.bytes / Math.max(total, 1) * 100}%`, background: p.color}} title={`${p.name}: ${size(p.bytes)}`} />)}
      </div>
      <ul className="fu-stlegend">{parts.map(p => <li key={p.name}><i className={p.cls} style={{background: p.color}} />{p.name}</li>)}</ul>
      <p>{s.limit ? `Fusion takes ${size(s.used)} of the ${s.total_gb} GB you allow it.` : `Fusion takes ${size(fusion)}.`}</p>
    </section>
  );
}

function OneTip({t, f, busy, onAsk}: {t: Tip; f?: Feature; busy: boolean; onAsk: (a: Ask) => void}) {
  let act = {downloads: 'Remove', off: 'Turn off', made: 'Clear', page: 'Open'}[t.do];
  return (
    <div className="fu-strow fu-sttip" data-plain>
      <div><b>{t.title}</b><small>{`${size(t.bytes)}. ${t.text}`}</small></div>
      {t.do === 'page' || !f
        ? <a className="fu-btn fu-sm" href={f?.page || '/storage'} aria-label={`${act}: ${t.title}`} onClick={e => go(e, f?.page || '/storage')}>{act}</a>
        : <button type="button" className="fu-btn fu-sm" disabled={busy} aria-label={`${act}: ${t.title}`} onClick={() => onAsk({f, what: t.do as Ask['what']})}>{act}</button>}
    </div>
  );
}

function Amount({name, note, bytes}: {name: string; note: string; bytes: number}) {
  return <li><div className="fu-strow" data-plain><div><b>{name}</b><small>{note}</small></div><span className="fu-stsize">{size(bytes) || '0 B'}</span></div></li>;
}

function OneFeature({f, busy, onAsk}: {f: Feature; busy: boolean; onAsk: (a: Ask) => void}) {
  let made = MADE[f.id];
  return (
    <>
      <BackToStorage />
      <section className="fu-stcard" aria-label={f.name}>
        <div className="fu-sthead"><Tile id={f.id} big /><div><h1>{f.name}</h1><p>{f.about}</p></div></div>
        <ul>
          {f.on != null && (
            <li><div className="fu-strow" data-plain><div><b>{f.name}</b><small>{f.on ? 'On' : 'Off'}</small></div>
              <Switch aria-label={f.name} isSelected={f.on} isDisabled={busy} onChange={() => onAsk({f, what: 'off'})} /></div></li>
          )}
        </ul>
      </section>
      {f.on != null && <p className="fu-stnote">{f.on ? `If you turn this off: ${lower(f.off_says)}` : f.off_says}</p>}
      <section className="fu-stcard" aria-label="What it takes">
        <ul>
          {f.fetches && <Amount name="Downloads" note="Models. Fusion can download them again" bytes={f.downloads} />}
          {f.makes && <Amount name={made?.name ?? 'Made by Fusion'} note="Fusion can make or fetch them again" bytes={f.made} />}
          {(f.kept > 0 || !f.fetches && !f.makes) && <Amount name={f.id === 'system' ? 'Settings and programs' : 'Your things'} note={f.id === 'system' ? 'Fusion needs these' : 'Kept until you delete them yourself'} bytes={f.kept} />}
          {f.last_used != null && <li><div className="fu-strow" data-plain><div><b>Last used</b></div><span className="fu-stsize">{ago(f.last_used)}</span></div></li>}
        </ul>
      </section>
      {f.page && f.page !== `/storage/${f.id}` && (
        <section className="fu-stcard"><a className="fu-stact" href={f.page} onClick={e => go(e, f.page!)}>{f.kept > 0 ? `Open ${f.name} to choose what to delete` : `Open ${f.name}`}</a></section>
      )}
      {f.fetches && (
        <>
          <section className="fu-stcard"><button type="button" className="fu-stact" disabled={busy || !f.downloads} onClick={() => onAsk({f, what: 'downloads'})}>Remove downloads</button></section>
          <p className="fu-stnote">{f.downloads
            ? `Frees ${size(f.downloads)}. Nothing of yours is deleted.`
            : f.on === false ? 'Nothing is downloaded, and nothing will be while this is off.' : 'Nothing is downloaded. Fusion downloads what it needs when you use this.'}</p>
        </>
      )}
      {f.makes && (
        <>
          <section className="fu-stcard"><button type="button" className="fu-stact" data-bad disabled={busy || !f.made} onClick={() => onAsk({f, what: 'made'})}>{made?.act ?? 'Delete what it made'}</button></section>
          <p className="fu-stnote">{f.made_says}</p>
        </>
      )}
    </>
  );
}

function lower(t: string) {
  return /^(Fusion|Ask|Chats)\b/.test(t) ? t : t.charAt(0).toLowerCase() + t.slice(1);
}
