// Exploring a remote (the default store first): its folders and files; download a file, upload files into the
// folder (choose them, or drop them on the list), copy files or folders to another place in any remote, make a
// folder. Everything goes through rclone on the Fusion side.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {DropZone} from '@react-spectrum/s2/DropZone';
import {FileTrigger} from '@react-spectrum/s2/FileTrigger';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {TableView, TableHeader, Column, TableBody, Row, Cell} from '@react-spectrum/s2/TableView';
import type {Selection} from '@react-spectrum/s2/TableView';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Download from '@react-spectrum/s2/icons/Download';
import Folder from '@react-spectrum/s2/icons/Folder';
import FolderAdd from '@react-spectrum/s2/icons/FolderAdd';
import Copy from '@react-spectrum/s2/icons/Copy';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import UploadToCloud from '@react-spectrum/s2/icons/UploadToCloud';
import {post, useApi} from '../api';
import {runInBackground} from '../jobs';
import {size, dateTime} from '../format';
import {download} from '../download';

interface Entry {name: string; path: string; dir: boolean; size: number | null; modified: string | null}

function join(folder: string, name: string) {
  return folder + (folder.endsWith(':') || folder.endsWith('/') ? '' : '/') + name;
}

function parent(path: string) {
  let i = path.indexOf(':');
  let rest = path.slice(i + 1).replace(/\/+$/, '');
  return rest.includes('/') ? path.slice(0, i + 1) + rest.slice(0, rest.lastIndexOf('/')) : path.slice(0, i + 1);
}

export function Explorer({remotes, start}: {remotes: string[]; start: string}) {
  let [path, setPath] = useState(start || (remotes[0] ? remotes[0] + ':' : ''));
  let list = useApi<Entry[]>(path ? `/api/storage/browse?path=${encodeURIComponent(path)}` : null);
  let [selected, setSelected] = useState<Selection>(new Set());
  let [uploading, setUploading] = useState<{name: string; done: number; total: number} | null>(null);
  let [copying, setCopying] = useState(false);
  let [making, setMaking] = useState(false);
  useEffect(() => setSelected(new Set()), [path]);
  useEffect(() => {
    if (!path && (start || remotes[0])) {
      setPath(start || remotes[0] + ':');
    }
  }, [start, remotes.join(',')]);
  let entries = list.data || [];
  let picked = selected === 'all' ? entries.map(e => e.path) : [...selected].map(String);
  let one = picked.length === 1 ? entries.find(e => e.path === picked[0]) : undefined;
  let remote = path.slice(0, path.indexOf(':'));
  let crumbs = (() => {
    let rest = path.slice(path.indexOf(':') + 1).split('/').filter(Boolean);
    return [{label: remote + ':', path: remote + ':'}, ...rest.map((p, i) => ({label: p, path: `${remote}:${rest.slice(0, i + 1).join('/')}`}))];
  })();

  let upload = (files: File[]) => {
    if (!files.length || !path) {
      return;
    }
    let form = new FormData();
    files.forEach(f => form.append('file', f, f.name));
    let total = files.reduce((a, f) => a + f.size, 0);
    setUploading({name: files.length === 1 ? files[0].name : `${files.length} files`, done: 0, total});
    let xhr = new XMLHttpRequest();
    xhr.open('POST', `/api/storage/upload?path=${encodeURIComponent(path)}`);
    xhr.setRequestHeader('X-Fusion', '1');
    xhr.setRequestHeader('X-Pytts', '1');
    xhr.upload.onprogress = e => setUploading(u => u && {...u, done: e.loaded, total: e.total || u.total});
    xhr.onload = () => {
      setUploading(null);
      if (xhr.status >= 200 && xhr.status < 300) {
        ToastQueue.positive(`Uploaded to ${path}`, {timeout: 3000});
        list.reload();
      } else {
        let msg = xhr.responseText;
        try {
          msg = JSON.parse(xhr.responseText).error;
        } catch {
          // plain text
        }
        ToastQueue.negative(msg || `Upload failed (${xhr.status})`);
      }
    };
    xhr.onerror = () => {
      setUploading(null);
      ToastQueue.negative('Upload failed: the connection dropped');
    };
    xhr.send(form);
  };

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
        <Picker label="Remote" value={remote || null} onChange={k => setPath(String(k) + ':')} styles={style({width: 220})}
          isDisabled={!remotes.length} placeholder={remotes.length ? 'Choose one' : 'Add a remote first'}>
          {remotes.map(r => <PickerItem key={r} id={r}>{r}</PickerItem>)}
        </Picker>
        <TextField label="Path" value={path} onChange={setPath} styles={style({width: 360})} />
        <ActionButton aria-label="Look again" onPress={() => list.reload()}><Refresh /></ActionButton>
      </div>
      {path && (
        <div className={style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap', font: 'body-sm'})}>
          {crumbs.map((c, i) => (
            <span key={c.path} className={style({display: 'flex', alignItems: 'center', gap: 4})}>
              {i > 0 && <span className={style({color: 'neutral-subdued'})}>/</span>}
              <ActionButton size="S" isQuiet onPress={() => setPath(c.path)}>{c.label}</ActionButton>
            </span>
          ))}
        </div>
      )}
      <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <ActionButton isDisabled={!path || parent(path) === path} onPress={() => setPath(parent(path))}>Up</ActionButton>
        <FileTrigger allowsMultiple onSelect={fl => upload(fl ? Array.from(fl) : [])}>
          <ActionButton isDisabled={!path || !!uploading}><UploadToCloud /><Text>Upload files</Text></ActionButton>
        </FileTrigger>
        <ActionButton isDisabled={!one || one.dir} onPress={() => {
          if (one) {
            download(`/api/storage/download?path=${encodeURIComponent(one.path)}`, one.path.split('/').pop());
          }
        }}><Download /><Text>Download</Text></ActionButton>
        <ActionButton isDisabled={!picked.length} onPress={() => setCopying(true)}><Copy /><Text>Copy to…</Text></ActionButton>
        <ActionButton isDisabled={!path} onPress={() => setMaking(true)}><FolderAdd /><Text>New folder</Text></ActionButton>
        {picked.length > 0 && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{picked.length} selected</span>}
      </div>
      {uploading && (
        <ProgressBar label={`Uploading ${uploading.name}`} value={uploading.done} maxValue={uploading.total || 1}
          valueLabel={`${size(uploading.done)} of ${size(uploading.total)}`} styles={style({maxWidth: 560})} />
      )}
      {list.error && <span className={style({font: 'body-sm', color: 'negative'})}>{list.error.message}</span>}
      <DropZone styles={style({width: 'full'})}
        getDropOperation={() => (path ? 'copy' : 'cancel')}
        onDrop={async e => {
          let files: File[] = [];
          for (let item of e.items) {
            if (item.kind === 'file') {
              files.push(await item.getFile());
            }
          }
          upload(files);
        }}>
        <TableView aria-label={`Files in ${path}`} selectionMode="multiple" selectedKeys={selected} onSelectionChange={setSelected}
          onAction={key => {
            let e = entries.find(x => x.path === key);
            if (e?.dir) {
              setPath(e.path);
            }
          }} styles={entries.length ? style({width: 'full'}) : style({width: 'full', height: 200})} loadingState={list.loading ? 'loading' : 'idle'}>
          <TableHeader>
            <Column isRowHeader minWidth={280}>Name</Column>
            <Column>Size</Column>
            <Column>Modified</Column>
          </TableHeader>
          <TableBody items={entries} renderEmptyState={() => <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{path ? 'Empty. Drop files here to upload them.' : 'Choose a remote.'}</span>}>
            {e => (
              <Row id={e.path} textValue={e.name}>
                <Cell>
                  <span className={style({display: 'flex', alignItems: 'center', gap: 8})}>
                    {e.dir && <Folder />}
                    <span className={style({overflowWrap: 'anywhere'})}>{e.name}</span>
                  </span>
                </Cell>
                <Cell>{e.dir ? '' : size(e.size)}</Cell>
                <Cell>{e.modified ? dateTime(new Date(e.modified).getTime() / 1000) : ''}</Cell>
              </Row>
            )}
          </TableBody>
        </TableView>
      </DropZone>
      <DialogContainer onDismiss={() => setCopying(false)}>
        {copying && <CopyTo paths={picked} remotes={remotes} from={path} onDone={() => list.reload()} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setMaking(false)}>
        {making && <NewFolder at={path} onDone={() => list.reload()} />}
      </DialogContainer>
    </div>
  );
}

function CopyTo({paths, remotes, from, onDone}: {paths: string[]; remotes: string[]; from: string; onDone: () => void}) {
  let [remote, setRemote] = useState(from.slice(0, from.indexOf(':')) || remotes[0] || '');
  let [folder, setFolder] = useState(from.slice(from.indexOf(':') + 1));
  let [busy, setBusy] = useState(false);
  let what = paths.length === 1 ? paths[0].split('/').pop()?.split(':').pop() : `${paths.length} items`;
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{`Copy ${paths.length === 1 ? paths[0].split('/').pop()?.split(':').pop() : `${paths.length} items`}`}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <span className={style({font: 'body-sm'})}>Copied, not moved: they stay where they are too. Folders are copied with everything in them.</span>
              <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
                <Picker label="To remote" value={remote || null} onChange={k => setRemote(String(k))} styles={style({width: 200})}>
                  {remotes.map(r => <PickerItem key={r} id={r}>{r}</PickerItem>)}
                </Picker>
                <TextField label="Folder" value={folder} onChange={setFolder} styles={style({flexGrow: 1})} />
              </div>
              <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                It runs in the background: this closes at once, and its progress and Stop are under Jobs, top right.
              </span>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!remote} isPending={busy}
              onPress={async () => {
                setBusy(true);
                let to = `${remote}:${folder.replace(/^\/+/, '')}`;
                let id = await runInBackground({
                  title: `Copying ${what} to ${to}`,
                  request: () => post('/api/storage/copy', {paths, to}),
                  onEnd: () => onDone()
                });
                setBusy(false);
                if (id) {
                  close();
                }
              }}>Copy</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function NewFolder({at, onDone}: {at: string; onDone: () => void}) {
  let [name, setName] = useState('');
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">New folder</Heading>
          <Content><TextField label={`In ${at}`} value={name} onChange={setName} autoFocus styles={style({width: 'full'})} /></Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!name.trim() || /[\\/]/.test(name)} onPress={async () => {
              try {
                await post('/api/storage/mkdir', {path: join(at, name.trim())});
                onDone();
                close();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Make it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
