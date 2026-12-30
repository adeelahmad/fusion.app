// /find/folders - the text files of the folders Ask may read, searched where they are, by words and by meaning
// (POST /api/folders/search, ADR-191). Nothing is brought into the library.
import {useEffect, useState} from 'react';
import {post, useApi} from '../api';
import {ErrorNote, Loading, Page, PageHeader} from '../components/Page';
import {plural} from '../format';
import {navigate, setParams, useLocation} from '../router';
import './search.css';

interface Reading {done: number; of: number; going: boolean; problem: string}
interface Hit {path: string; full: string; line: number; end: number; heading: string; text: string; by: string[]}
interface Found {
  hits: Hit[]; files: number; capped: boolean; left: number; problem: string; closest: boolean; reading: Reading | null;
}
interface Folders {folders: {id: string; label: string; path: string}[]}

function Result({h}: {h: Hit}) {
  let [said, setSaid] = useState('');
  return (
    <li className="fu-folderhit">
      <div>
        <h2>{h.path}<span>{h.end > h.line ? `, lines ${h.line} to ${h.end}` : `, line ${h.line}`}</span></h2>
        <button type="button" className="fu-link" aria-label={`Copy the path of ${h.path}`} onClick={() => navigator.clipboard.writeText(h.full).then(
          () => setSaid('Copied'), () => setSaid('Your browser didn’t allow copying'))}>{said || 'Copy path'}</button>
      </div>
      <p>{[h.heading, h.by.length > 1 ? 'By words and by meaning' : `By ${h.by[0]}`].filter(Boolean).join(' · ')}</p>
      <pre tabIndex={0} aria-label={`From ${h.path}`}>{h.text}</pre>
    </li>
  );
}

export default function FoldersPage() {
  let {params} = useLocation();
  let {data: all, error: listError, reload} = useApi<Folders>('/api/folders');
  let q = params.get('q') || '';
  let folder = params.get('folder') || '';
  let by = params.get('by') || 'both';
  let glob = params.get('glob') || '';
  let [typed, setTyped] = useState(q);
  let [files, setFiles] = useState(glob);
  let [found, setFound] = useState<Found | null>(null);
  let [error, setError] = useState<any>(null);
  let [busy, setBusy] = useState(false);
  let [again, setAgain] = useState(0);
  let any = !!all?.folders.length;
  useEffect(() => setTyped(q), [q]);
  useEffect(() => setFiles(glob), [glob]);
  useEffect(() => {
    if (!q || !any) {
      setFound(null);
      return;
    }
    let live = true;
    setBusy(true);
    setError(null);
    post<Found>('/api/folders/search', {q, folder, glob, by: by === 'pattern' ? 'words' : by, pattern: by === 'pattern'}).then(
      r => live && setFound(r), e => live && setError(e)).finally(() => live && setBusy(false));
    return () => {
      live = false;
    };
  }, [q, folder, by, glob, any, again]);
  // while files are being read by meaning, more may be found
  let going = found?.reading?.going;
  useEffect(() => {
    if (going) {
      let t = setInterval(() => setAgain(n => n + 1), 5000);
      return () => clearInterval(t);
    }
  }, [going]);
  return (
    <Page>
      <PageHeader title="Search a folder" />
      <p className="fu-findnote">Notes, code and other text files in the folders you let Chats read, searched where they are. Nothing is copied into your library.</p>
      <ErrorNote error={listError} onRetry={reload} />
      {!all && !listError && <Loading />}
      {all && !any && (
        <p className="fu-findnone">No folder is picked yet. <a className="fu-link" href="/settings/ask" onClick={e => {
          e.preventDefault();
          navigate('/settings/ask');
        }}>Add one in Settings › Search and chats</a>, under Folders on this computer.</p>
      )}
      {any && (
        <form className="fu-folderform" onSubmit={e => {
          e.preventDefault();
          setParams({q: typed.trim() || null, glob: files.trim() || null}, {replace: false});
        }}>
          <div className="fu-advfield"><label htmlFor="folder-q">What to look for</label>
            <input id="folder-q" value={typed} onChange={e => setTyped(e.target.value)} placeholder="where the tide is worked out" autoComplete="off" /></div>
          <div className="fu-advfield"><label htmlFor="folder-in">Folder</label>
            <select id="folder-in" value={folder} onChange={e => setParams({folder: e.target.value || null})}>
              <option value="">All of them</option>
              {all!.folders.map(f => <option key={f.id} value={f.label}>{f.label}</option>)}
            </select></div>
          <div className="fu-advfield"><label htmlFor="folder-by">How</label>
            <select id="folder-by" value={by} onChange={e => setParams({by: e.target.value === 'both' ? null : e.target.value})}>
              <option value="both">By words and by meaning</option>
              <option value="words">Only the words</option>
              <option value="meaning">Only by meaning</option>
              <option value="pattern">A pattern (regular expression)</option>
            </select></div>
          <div className="fu-advfield"><label htmlFor="folder-glob">Only files like</label>
            <input id="folder-glob" value={files} onChange={e => setFiles(e.target.value)} placeholder="*.md" autoComplete="off" /></div>
          <button type="submit" className="fu-btn fu-primary">Search</button>
        </form>
      )}
      <ErrorNote error={error} onRetry={() => setAgain(n => n + 1)} />
      {busy && !found && <Loading label="Searching" />}
      {found && q && (
        <div aria-busy={busy}>
          <p className="fu-findnote" role="status">{found.hits.length ? `${plural(found.hits.length, 'place')} found in ${plural(found.files, 'file')}` : `Nothing found in ${plural(found.files, 'file')}`}</p>
          {found.closest && found.hits.length > 0 && <p className="fu-findnote">Nothing says this outright. These are only the closest by meaning, and may not be about it.</p>}
          {found.problem && <p className="fu-findnote">{`By words only. ${found.problem}`}</p>}
          {found.reading?.problem && <p className="fu-findnote">{`Reading by meaning stopped. ${found.reading.problem}`}</p>}
          {going && <p className="fu-findnote">{`Reading the files by meaning: ${found.reading!.done.toLocaleString()} of ${found.reading!.of.toLocaleString()}. More may be found as it goes on.`}</p>}
          {found.capped && <p className="fu-findnote">Only the first files were looked at. Pick a folder, or say which files.</p>}
          <ul className="fu-folderhits">{found.hits.map(h => <Result key={`${h.full}:${h.line}`} h={h} />)}</ul>
        </div>
      )}
    </Page>
  );
}
