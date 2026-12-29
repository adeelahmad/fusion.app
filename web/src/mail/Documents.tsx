// "Add to documents" on an attachment or on an email (ADR-196): it becomes a file of its own in Fusion, then the same
// form every document has (people/PaperCard) asks for its category and whose it is, both optional.
import {useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {size} from '../format';
import {navigate} from '../router';
import {Line, LineIcon} from '../shell/icons';
import {PaperForm} from '../people/PaperCard';
import {oops} from './model';

export interface Filing {ref: string; people: string[]}

/** The form, once there's something to file. */
export function FileIt({filing, onClose, onDone}: {filing: Filing | null; onClose: () => void; onDone?: () => void}) {
  return (
    <DialogContainer onDismiss={onClose}>
      {filing && <PaperForm target={filing.ref} people={filing.people} onDone={onDone} />}
    </DialogContainer>
  );
}

export const iconOf = (mime: string): LineIcon => (mime.startsWith('image/') ? 'picture' : mime.startsWith('video/') ? 'video' : mime.startsWith('audio/') ? 'mic' : mime === 'message/rfc822' ? 'mail' : 'doc');

export const fileHref = (id: number, n: number, download?: boolean) => `/api/mail/inbox/${id}/files/${n}${download ? '?download=1' : ''}`;

const SHOWS = /^(image\/(png|jpeg|gif|webp|avif)|application\/pdf|text\/plain|audio\/|video\/)/;

/** An email's attachments: each opens, downloads, or goes to Documents or the library. */
export function Attachments({id, files, people, onChange}: {id: number; files: {name: string; mime: string; size: number}[]; people: string[]; onChange?: () => void}) {
  let [filing, setFiling] = useState<Filing | null>(null);
  let [busy, setBusy] = useState(0);
  let keep = async (n: number, then: (ref: string) => void) => {
    setBusy(n);
    try {
      let r = await post<{ref: string}>(`/api/mail/inbox/${id}/files/${n}/keep`);
      then(r.ref);
      onChange?.();
    } catch (e) {
      oops(e);
    } finally {
      setBusy(0);
    }
  };
  if (!files.length) {
    return null;
  }
  return (
    <section className="fu-mailfiles" aria-label={files.length === 1 ? 'Attachment' : `${files.length} attachments`}>
      <ul>
        {files.map((f, i) => {
          let shows = SHOWS.test(f.mime);
          return (
            <li key={i}>
              <a className="fu-mailfile" href={fileHref(id, i + 1, !shows)} target={shows ? '_blank' : undefined} rel="noreferrer" title={shows ? `Open ${f.name}` : `Download ${f.name}`}>
                {/^image\/(png|jpeg|gif|webp)$/.test(f.mime) && f.size < 8e6
                  ? <img src={fileHref(id, i + 1)} alt="" loading="lazy" /> : <span className="fu-mailfileicon"><Line name={iconOf(f.mime)} size={28} /></span>}
                <span><b>{f.name}</b><small>{size(f.size)}</small></span>
              </a>
              <div>
                <button type="button" className="fu-btn fu-sm" disabled={busy === i + 1} aria-label={busy === i + 1 ? undefined : `Add to documents: ${f.name}`} onClick={() => keep(i + 1, ref => setFiling({ref, people}))}>
                  {busy === i + 1 ? 'Adding…' : 'Add to documents'}
                </button>
                <button type="button" className="fu-mailmore" disabled={busy === i + 1} aria-label={`Add ${f.name} to your library`} title="Add to your library" onClick={() => keep(i + 1, ref => {
                  ToastQueue.positive('It’s in your library.', {timeout: 6000, actionLabel: 'Open', shouldCloseOnAction: true, onAction: () => navigate(`/resource/${ref}`)});
                })}><Line name="library" size={20} /></button>
                <a className="fu-mailmore" href={fileHref(id, i + 1, true)} download={f.name} aria-label={`Download ${f.name}`} title="Download"><Line name="download" size={20} /></a>
              </div>
            </li>
          );
        })}
      </ul>
      <FileIt filing={filing} onClose={() => setFiling(null)} onDone={onChange} />
    </section>
  );
}
