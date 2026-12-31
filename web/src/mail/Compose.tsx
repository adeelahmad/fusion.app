// Writing an email (ADR-196): a window at the bottom of the page (the whole screen on a phone), kept as it's typed.
// @ tags anything in Fusion, files are dropped in, and what's sent waits ten seconds so it can be taken back.
import {KeyboardEvent, useCallback, useEffect, useId, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {ApiError, del, get, post, put, useApi} from '../api';
import {size} from '../format';
import {Line} from '../shell/icons';
import {Addresses} from './Addresses';
import {Menu, Tap, When} from './bits';
import {Drafted} from './Drafted';
import {useAtRich} from '../mention/rich';
import {Draft, keep, looksRight, MailAccount, nameIn, off, oops, Own, people, soon, Template} from './model';

export type Begin = {mode: 'new' | 'reply' | 'all' | 'forward' | 'draft'; about?: number; to?: string; subject?: string; html?: string; account?: string} | {id: number};

type Fields = Partial<Pick<Draft, 'account' | 'to' | 'cc' | 'bcc' | 'subject' | 'html' | 'remind'>> & {quoted?: null};

const TITLES = {new: 'New email', reply: 'Reply', all: 'Reply to all', forward: 'Forward', draft: 'Draft'};
/** Words that say a file comes with it. */
const ATTACHED = /\b(attached|attachment|attaching|enclosed)\b/i;
const LARGEST_PICTURE = 6e6;
const REMIND: [number, string][] = [[2, '2 days'], [4, '4 days'], [7, 'a week'], [14, 'two weeks']];

export function Compose({begin, accounts, onClose, onChange, onAgain}: {
  begin: Begin; accounts: MailAccount[]; onClose: () => void; onChange: () => void; onAgain: (id: number) => void;
}) {
  let [d, setD] = useState<Draft | null>(null);
  let [error, setError] = useState('');
  let [saved, setSaved] = useState<'' | 'saving' | 'saved' | 'failed'>('');
  let [small, setSmall] = useState(false);
  let [large, setLarge] = useState(false);
  let [copies, setCopies] = useState(false);
  let [quote, setQuote] = useState(false);
  let [busy, setBusy] = useState(false);
  let [uploading, setUploading] = useState(0);
  let [dropping, setDropping] = useState(false);
  let [sure, setSure] = useState('');
  let [doubts, setDoubts] = useState<string[]>([]);
  let own = useApi<Own>('/api/mail/own');
  let [naming, setNaming] = useState<string | null>(null);
  let [drafting, setDrafting] = useState(false);
  let id = useId();
  let body = useRef<HTMLDivElement>(null);
  let picker = useRef<HTMLInputElement>(null);
  let wait = useRef<Fields>({});
  let timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  let going = useRef<Promise<unknown>>(Promise.resolve());
  let one = useRef<number | null>(null);
  let gone = useRef(false);

  useEffect(() => {
    let on = true;
    ('id' in begin ? get<Draft>(`/api/mail/drafts/${begin.id}`) : post<Draft>('/api/mail/drafts', {...begin, off: off()})).then(r => {
      if (on) {
        one.current = r.id;
        setD(r);
        setCopies(!!(r.cc || r.bcc));
        onChange();
      }
    }, e => on && setError(e.message));
    return () => {
      on = false;
    };
  }, []);  // eslint-disable-line react-hooks/exhaustive-deps

  // what's written is put in the box once: after that the box is what's written
  useEffect(() => {
    if (d && body.current && !body.current.dataset.filled) {
      body.current.dataset.filled = 'yes';
      body.current.innerHTML = d.html || '<div><br></div>';
      document.execCommand('defaultParagraphSeparator', false, 'div');
      if (d.to) {
        body.current.focus();
        let s = window.getSelection();
        s?.collapse(body.current.firstChild || body.current, 0);
      }
    }
  }, [d]);

  let flush = useCallback(async () => {
    if (timer.current) {
      clearTimeout(timer.current);
      timer.current = null;
    }
    let what = wait.current;
    if (!Object.keys(what).length || !one.current || gone.current) {
      return going.current;
    }
    wait.current = {};
    setSaved('saving');
    going.current = going.current.then(() => put(`/api/mail/drafts/${one.current}`, what)).then(() => setSaved(Object.keys(wait.current).length ? 'saving' : 'saved'), e => {
      wait.current = {...what, ...wait.current};
      setSaved('failed');
      throw e;
    });
    let now = going.current;
    going.current = now.catch(() => {});
    return now;
  }, []);
  let later = (f: Fields) => {
    wait.current = {...wait.current, ...f};
    setSure('');
    setError('');
    if (timer.current) {
      clearTimeout(timer.current);
    }
    timer.current = setTimeout(() => flush().catch(() => {}), 700);
  };
  let set = (f: Fields) => {
    setD(x => x && {...x, ...f, quoted: f.quoted === null ? '' : x.quoted});
    later(f);
  };
  let wrote = useCallback(() => later({html: body.current?.innerHTML || ''}), []);  // eslint-disable-line react-hooks/exhaustive-deps
  let tag = useAtRich(body, wrote);

  // closing the tab keeps what's written
  useEffect(() => {
    let leave = () => {
      flush().catch(() => {});
    };
    window.addEventListener('pagehide', leave);
    return () => {
      window.removeEventListener('pagehide', leave);
      leave();
    };
  }, [flush]);

  let empty = () => !!d && !d.to && !d.cc && !d.bcc && !d.subject && !d.files.length && !body.current?.innerText.replace(accountOf()?.signature || '', '').trim() && !body.current?.querySelector('img');
  let accountOf = () => accounts.find(a => a.id === d?.account);
  let close = async () => {
    if (d && empty()) {
      gone.current = true;
      await del(`/api/mail/drafts/${d.id}`).catch(() => {});
    } else {
      await flush().catch(() => {});
    }
    onChange();
    onClose();
  };
  let discard = async () => {
    if (!d) {
      return onClose();
    }
    if (!empty() && sure !== 'discard') {
      return setSure('discard');
    }
    gone.current = true;
    try {
      await del(`/api/mail/drafts/${d.id}`);
      onChange();
      onClose();
    } catch (e) {
      gone.current = false;
      oops(e);
    }
  };

  let attach = async (files: File[]) => {
    if (!d) {
      return;
    }
    for (let f of files) {
      setUploading(n => n + 1);
      try {
        let res = await fetch(`/api/mail/drafts/${d.id}/files?name=${encodeURIComponent(f.name)}`, {
          method: 'POST', credentials: 'same-origin', body: f,
          headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': f.type || 'application/octet-stream'}
        });
        let r = await res.json().catch(() => null);
        if (!res.ok) {
          throw new ApiError(r?.error || `${f.name} couldn’t be attached.`, res.status);
        }
        setD(x => x && {...x, files: r.files});
        setSure('');
      } catch (e) {
        oops(e);
      } finally {
        setUploading(n => n - 1);
      }
    }
  };
  let into = (files: File[]) => {
    // pictures pasted into the words go where the cursor is
    for (let f of files) {
      if (!/^image\/(png|jpeg|gif|webp)$/.test(f.type) || f.size > LARGEST_PICTURE) {
        attach([f]);
        continue;
      }
      let r = new FileReader();
      r.onload = () => {
        body.current?.focus();
        document.execCommand('insertImage', false, String(r.result));
        wrote();
      };
      r.readAsDataURL(f);
    }
  };

  let send = async (at?: Date) => {
    if (!d || busy) {
      return;
    }
    let all = [d.to, d.cc, d.bcc].flatMap(people);
    let wrong = all.find(p => !looksRight(p));
    if (!all.length || wrong) {
      return setError(wrong ? `“${wrong}” isn’t an email address.` : 'Add who it goes to first.');
    }
    if (uploading) {
      return setError('A file is still being added. Try again in a moment.');
    }
    let words = body.current?.innerText || '';
    let doubt = [!d.subject.trim() && 'There’s no subject.', !d.files.length && ATTACHED.test(words + d.subject) && 'You wrote that something’s attached, but there’s no file.'].filter(x => !!x) as string[];
    if (sure !== 'send' && doubt.length) {
      setDoubts(doubt);
      return setSure('send');
    }
    setBusy(true);
    try {
      await flush();
      await post(`/api/mail/drafts/${d.id}/send`, at ? {at: at.getTime() / 1000} : {});
      gone.current = true;
      let which = d.id;
      ToastQueue.neutral(at ? `It goes ${soon(at)}` : 'Sending', {
        timeout: 9500, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => {
          post(`/api/mail/drafts/${which}/unsend`).then(() => onAgain(which), oops);
        }
      });
      onChange();
      onClose();
    } catch (e: any) {
      setError(e.message);
      setBusy(false);
    }
  };

  let format = (what: string, v?: string) => {
    body.current?.focus();
    document.execCommand(what, false, v);
    wrote();
  };
  // a letter written before, put where the cursor is, with who it's to where it says {name}
  let use = (t: Template) => {
    let who = people(d?.to || '')[0];
    let name = who && nameIn(who) !== who ? nameIn(who).split(/\s+/)[0].replace(/,$/, '') : '';
    let safe = document.createElement('i');
    safe.textContent = name;
    let s = window.getSelection();
    if (!s?.rangeCount || !body.current?.contains(s.anchorNode)) {
      body.current?.focus();
      s?.collapse(body.current!.firstChild || body.current, 0);
    }
    document.execCommand('insertHTML', false, t.html.replace(/ ?\{name\}/g, x => (name ? (x[0] === ' ' ? ' ' : '') + safe.innerHTML : '')));
    if (t.subject && !d?.subject) {
      set({subject: t.subject});
    }
    wrote();
  };
  // a draft written from the library goes above what's there (the signature, or what was typed)
  let putIn = (plain: string) => {
    let lines = plain.split('\n').map(l => {
      let one = document.createElement('div');
      l.trim() ? one.textContent = l : one.append(document.createElement('br'));
      return one.outerHTML;
    });
    if (body.current?.firstElementChild?.textContent?.trim()) {
      lines.push('<div><br></div>', '<div><br></div>'); // (the last one joins the line it's put before)
    }
    body.current?.focus();
    window.getSelection()?.collapse(body.current!, 0);
    document.execCommand('insertHTML', false, lines.join(''));
    setDrafting(false);
    wrote();
  };
  let keepIt = async (name: string) => {
    let copy = body.current!.cloneNode(true) as HTMLElement;
    // (every email gets its signature by itself)
    let mine = accountOf()?.signature.trim();
    [...copy.children].filter(x => mine && x.textContent?.replace(/\s+/g, '') === mine.replace(/\s+/g, '')).forEach(x => x.remove());
    try {
      await keep('templates', {name, subject: d?.subject || '', html: copy.innerHTML});
      own.reload();
      setNaming(null);
      ToastQueue.neutral('Kept as a template', {timeout: 2500});
    } catch (e) {
      oops(e);
    }
  };
  let [linking, setLinking] = useState<Range | null>(null);
  let [href, setHref] = useState('');
  let link = () => {
    let s = window.getSelection();
    if (s?.rangeCount && body.current?.contains(s.anchorNode)) {
      setHref('');
      setLinking(s.getRangeAt(0).cloneRange());
    }
  };
  let linked = () => {
    let s = window.getSelection();
    let to = href.trim();
    if (linking && to && s) {
      to = /^(https?:|mailto:)/i.test(to) ? to : looksRight(to) ? `mailto:${to}` : `https://${to}`;
      body.current?.focus();
      s.removeAllRanges();
      s.addRange(linking);
      if (linking.collapsed) {
        let safe = document.createElement('a');
        safe.href = to;
        safe.textContent = href.trim();
        document.execCommand('insertHTML', false, `${safe.outerHTML}&nbsp;`);
      } else {
        document.execCommand('createLink', false, to);
      }
      wrote();
    }
    setLinking(null);
  };

  let keys = (e: KeyboardEvent) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
      e.preventDefault();
      send();
    } else if (e.key === 'Escape' && !e.defaultPrevented) {
      e.preventDefault();
      close();
    }
    e.stopPropagation();
  };

  let title = d?.subject || TITLES[d?.mode || ('mode' in begin ? begin.mode : 'draft')];
  let sending = d && d.state !== 'draft';
  return (
    <section className="fu-mailwrite" role="dialog" aria-label={title} data-small={small || undefined} data-large={large || undefined} data-drop={dropping || undefined} onKeyDown={keys}
      onDragOver={e => {
        if (e.dataTransfer.types.includes('Files')) {
          e.preventDefault();
          setDropping(true);
        }
      }}
      onDragLeave={e => !e.currentTarget.contains(e.relatedTarget as Node) && setDropping(false)}
      onDrop={e => {
        setDropping(false);
        if (e.dataTransfer.files.length) {
          e.preventDefault();
          attach([...e.dataTransfer.files]);
        }
      }}>
      <header>
        <button type="button" className="fu-mailtitle" aria-expanded={!small} onClick={() => setSmall(!small)}>{title}</button>
        <span className="fu-mailsaved" role="status">{saved === 'saving' ? 'Saving' : saved === 'saved' ? 'Saved' : saved === 'failed' ? 'Not saved' : ''}</span>
        <Tap icon={small ? 'up' : 'down'} label={small ? 'Open it again' : 'Make it small'} onPress={() => setSmall(!small)} />
        <span className="fu-mailbig"><Tap icon={large ? 'shrink' : 'grow'} label={large ? 'Smaller window' : 'Larger window'} pressed={large} onPress={() => { setLarge(!large); setSmall(false); }} /></span>
        <Tap icon="close" label="Save and close" hint="Esc" onPress={close} />
      </header>
      {!small && !d && <div className="fu-mailwait">{error ? <p role="alert">{error}</p> : <p>Opening it</p>}</div>}
      {d && (
        <div className="fu-mailpaper" hidden={small}>
          {sending && (
            <p className="fu-mailnote" role="status">
              <span>{d.state === 'waiting' ? `It’s waiting to go${d.send_at ? `: ${soon(new Date(d.send_at * 1000))}` : ''}.` : d.error || 'It didn’t go.'}</span>
              <button type="button" className="fu-link" onClick={() => post<Draft>(`/api/mail/drafts/${d.id}/unsend`).then(r => { setD(r); onChange(); }, oops)}>Change it</button>
            </p>
          )}
          <fieldset disabled={!!sending}>
            {accounts.length > 1 && (
              <div className="fu-mailto">
                <label htmlFor={`${id}-from`}>From</label>
                <select id={`${id}-from`} value={d.account} onChange={e => set({account: e.target.value})}>
                  {accounts.map(a => <option key={a.id} value={a.id}>{a.from_name ? `${a.from_name} (${a.user})` : a.user}</option>)}
                </select>
              </div>
            )}
            <Addresses label="To" value={d.to} onChange={to => set({to})} autoFocus={!d.to}>
              {!copies && <button type="button" className="fu-link" onClick={() => setCopies(true)}>Cc and Bcc</button>}
            </Addresses>
            {copies && <Addresses label="Cc" value={d.cc} onChange={cc => set({cc})} />}
            {copies && <Addresses label="Bcc" value={d.bcc} onChange={bcc => set({bcc})} />}
            <div className="fu-mailto">
              <label htmlFor={`${id}-subject`}>Subject</label>
              <input id={`${id}-subject`} value={d.subject} onChange={e => set({subject: e.target.value})} autoComplete="off" />
            </div>
          </fieldset>
          <div className="fu-mailscroll">
            <div ref={body} className="fu-mailbody" contentEditable={!sending} suppressContentEditableWarning role="textbox" aria-multiline="true" aria-label="Message" spellCheck
              {...tag.aria} data-placeholder="Write, or type @ to tag anything in Fusion"
              onInput={() => { wrote(); tag.look(); }} onKeyUp={e => !['ArrowUp', 'ArrowDown', 'Enter', 'Escape', 'Tab'].includes(e.key) && tag.look()} onClick={tag.look} onBlur={tag.close}
              onKeyDown={e => { tag.onKey(e); }}
              onPaste={e => {
                let files = [...e.clipboardData.files];
                if (files.length && !e.clipboardData.types.includes('text/html')) {
                  e.preventDefault();
                  into(files);
                }
              }} />
            {tag.list}
            {d.quoted && (
              <div className="fu-mailold">
                <button type="button" className="fu-mailquoted" aria-expanded={quote} aria-label={quote ? 'Hide the message below' : 'Show the message below'} title={quote ? 'Hide the message below' : 'Show the message below'} onClick={() => setQuote(!quote)}>•••</button>
                {quote && (
                  <>
                    <iframe title="The message below" sandbox="" srcDoc={`<!doctype html><meta charset="utf-8"><style>body{margin:8px;font:14px/1.5 system-ui,sans-serif;color:#1f1f1f;background:#fff;overflow-wrap:anywhere}img{max-width:100%}blockquote{margin:0 0 0 8px;padding-left:12px;border-left:2px solid #ccc}</style>${d.quoted}`} />
                    <button type="button" className="fu-link" onClick={() => set({quoted: null})}>Send without it</button>
                  </>
                )}
              </div>
            )}
          </div>
          {(d.files.length > 0 || uploading > 0) && (
            <ul className="fu-mailgoes" aria-label="Files that go with it">
              {d.files.map(f => (
                <li key={f.n + f.name}><Line name="attach" size={16} /><span>{f.name}</span><small>{size(f.size)}</small>
                  <button type="button" aria-label={`Take ${f.name} off`} onClick={() => del<Draft>(`/api/mail/drafts/${d!.id}/files/${f.n}`).then(r => setD(x => x && {...x, files: r.files}), oops)}><Line name="close" size={16} /></button></li>
              ))}
              {uploading > 0 && <li role="status">Adding a file</li>}
            </ul>
          )}
          {linking && (
            <form className="fu-mailline" onSubmit={e => { e.preventDefault(); e.stopPropagation(); linked(); }}>
              <label htmlFor={`${id}-link`}>Link to</label>
              <input id={`${id}-link`} value={href} autoFocus placeholder="example.com" onChange={e => setHref(e.target.value)} onKeyDown={e => {
                if (e.key === 'Escape') {
                  e.preventDefault();
                  e.stopPropagation();
                  setLinking(null);
                }
              }} />
              <button type="submit" className="fu-btn fu-sm">Add</button>
            </form>
          )}
          {naming !== null && (
            <form className="fu-mailline" onSubmit={e => { e.preventDefault(); e.stopPropagation(); keepIt(naming!.trim()); }}>
              <label htmlFor={`${id}-name`}>Template’s name</label>
              <input id={`${id}-name`} value={naming} autoFocus onChange={e => setNaming(e.target.value)} onKeyDown={e => {
                if (e.key === 'Escape') {
                  e.preventDefault();
                  e.stopPropagation();
                  setNaming(null);
                }
              }} />
              <button type="submit" className="fu-btn fu-sm" disabled={!naming.trim()}>Save</button>
            </form>
          )}
          {drafting && <Drafted draft={d.id} onUse={putIn} onClose={() => { setDrafting(false); body.current?.focus(); }} />}
          {error && <p className="fu-mailwrong" role="alert">{error}</p>}
          {sure === 'send' && <p className="fu-mailnote" role="alert"><span>{doubts.join(' ')}</span>{doubts.some(x => x.includes('file')) && <button type="button" className="fu-link" onClick={() => picker.current?.click()}>Add a file</button>}<button type="button" className="fu-link" onClick={() => send()}>Send it anyway</button></p>}
          {sure === 'discard' && <p className="fu-mailnote" role="alert"><span>Delete this draft for good?</span><button type="button" className="fu-link" onClick={discard}>Delete</button><button type="button" className="fu-link" onClick={() => setSure('')}>Keep it</button></p>}
          <footer>
            <span className="fu-mailsend">
              <button type="button" className="fu-btn fu-primary" disabled={busy || !!sending} title="Send (Ctrl or ⌘ and Enter)" onClick={() => send()}>{busy ? 'Sending' : 'Send'}</button>
              <When icon="clock" label="Send later" up start disabled={busy || !!sending} onPick={send} />
            </span>
            <span className="fu-mailtools" role="group" aria-label="How it looks" onMouseDown={e => (e.target as HTMLElement).closest('button') && e.preventDefault()}>
              <button type="button" className="fu-mailtap" aria-label="Bold" title="Bold (Ctrl or ⌘ B)" onClick={() => format('bold')}><b>B</b></button>
              <button type="button" className="fu-mailtap" aria-label="Italic" title="Italic (Ctrl or ⌘ I)" onClick={() => format('italic')}><i>I</i></button>
              <button type="button" className="fu-mailtap" aria-label="Underline" title="Underline (Ctrl or ⌘ U)" onClick={() => format('underline')}><u>U</u></button>
              <Tap icon="list" label="List" onPress={() => format('insertUnorderedList')} />
              <Tap icon="numbers" label="Numbered list" onPress={() => format('insertOrderedList')} />
              <Tap icon="link" label="Link" onPress={link} />
              <button type="button" className="fu-mailtap" aria-label="Tag something in Fusion" title="Tag something in Fusion (@)" onClick={() => {
                body.current?.focus();
                document.execCommand('insertText', false, /\S$/.test(window.getSelection()?.anchorNode?.textContent?.slice(0, window.getSelection()?.anchorOffset) || '') ? ' @' : '@');
                tag.look();
              }}>@</button>
            </span>
            {(d.mode === 'reply' || d.mode === 'all') && <Tap icon="assistant" label="Draft an answer from your files" pressed={drafting} onPress={() => setDrafting(!drafting)} disabled={!!sending} />}
            <Tap icon="attach" label="Add files" onPress={() => picker.current?.click()} disabled={!!sending} />
            <Menu icon="note" label="Templates" up disabled={!!sending} choices={[
              ...(own.data?.templates || []).map(t => ({id: String(t.id), label: t.name, onPick: () => use(t)})),
              {id: 'save', label: 'Save this as a template', icon: 'add' as const, line: !!own.data?.templates.length, onPick: () => setNaming(d!.subject)}
            ]} />
            <Menu icon="bell" label="Remind me if nobody answers" words={d.remind ? `${d.remind} days` : undefined} up disabled={!!sending} choices={[
              ...REMIND.map(([n, said]) => ({id: String(n), label: `If nobody answers in ${said}`, icon: d!.remind === n ? 'check' as const : undefined, onPick: () => set({remind: n})})),
              ...(d.remind ? [{id: 'none', label: 'No reminder', line: true, onPick: () => set({remind: null})}] : [])
            ]} />
            <span className="fu-mailend"><Tap icon="bin" label="Delete the draft" onPress={discard} disabled={!!sending} /></span>
            <input ref={picker} type="file" multiple hidden onChange={e => {
              attach([...(e.target.files || [])]);
              e.target.value = '';
            }} />
          </footer>
        </div>
      )}
      {dropping && <div className="fu-maildrop" aria-hidden="true">Drop files to add them</div>}
    </section>
  );
}
