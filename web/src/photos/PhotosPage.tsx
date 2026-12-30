// Photos: every photo and video, by day, newest first; the people, places and albums in them; what this day was in
// other years; and each as large as the screen, with simple edits (ADR-195).
import {ReactNode, useEffect, useMemo, useRef, useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {useApi} from '../api';
import {pickFiles} from '../capture/add';
import {AddTo} from '../collections/AddTo';
import {ErrorNote} from '../components/Page';
import {useEvents} from '../events';
import {plural} from '../format';
import {navigate, setParams, useLocation} from '../router';
import {TagFiles} from '../search/TagFiles';
import {go, PHONE, useMedia} from '../shell/Shell';
import {Line, LineIcon} from '../shell/icons';
import {MenuButton, Pills} from '../ui/fusion';
import {Act} from '../place/parts';
import {bin, putAway, save, share, star, canShare} from './actions';
import {Grid, Picked} from './Grid';
import {Choice, dayName, Explore, Group, Memory, Photo, small, usePhotos} from './model';
import {Viewer} from './Viewer';
import '../place/place.css';
import '../search/search.css';
import './photos.css';

const ONLY: Record<string, string> = {starred: 'Favourites', video: 'Videos', screenshot: 'Screenshots', archived: 'Put away'};
const SIZES = [110, 170, 260];

export function PhotosPage() {
  let {params} = useLocation();
  let phone = useMedia(PHONE);
  let show = params.get('show') || '';
  let choice: Choice = {
    only: params.get('only') || '', person: params.get('person') || '', place: params.get('place') || '', album: params.get('album') || '', day: params.get('day') || '', q: params.get('q') || ''
  };
  let photos = usePhotos(choice);
  let more = useApi<Explore>('/api/gallery/explore');
  let past = useApi<{years: Memory[]}>('/api/gallery/memories');
  useEvents(ev => {
    if (ev.type === 'gallery') {
      more.reload();
      past.reload();
    }
  });
  let [picked, setPicked] = useState<Picked>(new Map());
  let [dialog, setDialog] = useState<'album' | 'tag' | null>(null);
  let [zoom, setZoom] = useState(() => Number(localStorage.getItem('photos.size') ?? 1));
  let key = JSON.stringify(choice) + show;
  useEffect(() => setPicked(new Map()), [key]);

  // the photo that's open is in the address: Back closes it, and a link opens it
  let view = params.get('view');
  let [at, setAt] = useState(-1);
  let [goTo, setGoTo] = useState<{i: number} | null>(null);
  let opened = useRef(false);
  useEffect(() => {
    if (view && !photos.loading && photos.get(at)?.r !== view) {
      let live = true;
      photos.find(view).then(i => live && (i >= 0 ? setAt(i) : at < 0 && setParams({view: null})), () => {});
      return () => {
        live = false;
      };
    }
  }, [view, photos]);
  let look = (i: number, replace: boolean) => {
    setAt(i);
    photos.range(i, i).then(([p]) => p && setParams({view: p.r}, {replace}));
  };
  let close = () => {
    let i = at;
    if (opened.current) {
      window.history.back();
    } else {
      setParams({view: null});
    }
    opened.current = false;
    setGoTo({i});
  };
  // (the list got shorter while it was open: a photo was deleted)
  useEffect(() => {
    if (view && !photos.loading && photos.total && at >= photos.total) {
      look(photos.total - 1, true);
    }
  }, [photos.total]);

  let list = [...picked.values()];
  let refs = async () => [...picked.keys()];
  let clear = () => setPicked(new Map());
  let size = (phone ? [76, 118, 180] : SIZES)[zoom] ?? 170;
  let setSize = (n: number) => {
    setZoom(n);
    try {
      localStorage.setItem('photos.size', String(n));
    } catch { /* (private windows keep nothing) */ }
  };
  let of = choice.person || ONLY[choice.only || ''] || (choice.day && dayName(Number(choice.day)))
    || (choice.place && (more.data?.places.find(p => p.key === choice.place)?.name || choice.place))
    || (choice.album && (more.data?.albums.find(a => String(a.id) === choice.album)?.name || 'Album')) || (choice.q && `“${choice.q}”`) || '';
  let plain = !of && !show;
  let none = !photos.loading && !photos.error && !photos.total;
  let section = show || (choice.person ? 'people' : choice.place ? 'places' : choice.album ? 'albums' : choice.only && choice.only !== 'archived' ? choice.only : '');

  return (
    <div className="fu-ph">
      <div className="fu-phhead">
        <h1>{of || 'Photos & videos'}</h1>
        <form role="search" onSubmit={e => {
          e.preventDefault();
          let q = String(new FormData(e.currentTarget).get('q') || '').trim();
          navigate(q ? `/photos?q=${encodeURIComponent(q)}` : '/photos');
        }}>
          <Line name="search" size={20} />
          <input key={choice.q} name="q" type="search" defaultValue={choice.q} placeholder="A beach, a red car, a receipt…" aria-label="Search your photos" />
        </form>
        <Act icon="add" main onPress={() => pickFiles()}>Add photos</Act>
        <MenuButton small items={[
          ['/capture/google-photos', 'Bring them from Google Photos'], ['/capture/photos', 'Bring them from Apple Photos'],
          ['/photos?only=archived', `Put away${more.data?.archived ? ` (${more.data.archived})` : ''}`], ['/scenes', 'Find a moment in a video'], ['/duplicates', 'Find duplicates']
        ]} onPick={href => navigate(href)} align="end">More</MenuButton>
      </div>
      <nav className="fu-phnav" aria-label="Photos">
        {([['', 'All', 'picture', 1], ['starred', 'Favourites', 'heart', more.data?.starred], ['people', 'People', 'people', more.data?.people.length], ['places', 'Places', 'pin', more.data?.places.length],
          ['albums', 'Albums', 'folder', more.data?.albums.length], ['video', 'Videos', 'video', more.data?.videos], ['screenshot', 'Screenshots', 'screen', more.data?.screenshots]] as [string, string, LineIcon, number | undefined][])
          .filter(([id, , , n]) => n || section === id).map(([id, label, icon]) => {
            let href = !id ? '/photos' : ['people', 'places', 'albums'].includes(id) ? `/photos?show=${id}` : `/photos?only=${id}`;
            return <a key={id} href={href} aria-current={section === id && (!choice.q || !!id) ? 'page' : undefined} onClick={e => go(e, href)}><Line name={icon} size={18} />{label}</a>;
          })}
      </nav>
      {show ? <Shelf show={show} more={more.data} /> : (
        <>
          <ErrorNote error={photos.error} onRetry={photos.reload} />
          {plain && !!past.data?.years.length && <Memories years={past.data.years} />}
          {none ? <Nothing any={photos.any} choice={choice} /> : (
            <div className="fu-phtools">
              <span role="status">{photos.loading ? 'Looking…' : [photos.photos && plural(photos.photos, 'photo'), photos.videos && plural(photos.videos, 'video')].filter(Boolean).join(', ')}</span>
              <Pills label="Size" small value={String(zoom)} onChange={v => setSize(Number(v))} options={[['0', 'Months'], ['1', 'Days'], ['2', 'Large']]} />
            </div>
          )}
          {!none && <Grid photos={photos} picked={picked} setPicked={setPicked} size={size} months={zoom === 0} goTo={goTo} onOpen={i => {
            opened.current = true;
            look(i, false);
          }} />}
        </>
      )}
      {picked.size > 0 && (
        <div className="fu-phbar" role="region" aria-label="What’s picked">
          <button type="button" className="fu-iconbtn" aria-label="Pick none" onClick={clear}><Line name="close" size={20} /></button>
          <b role="status">{picked.size} picked</b>
          <span className="fu-phacts">
            <Act icon="heart" onPress={() => star(list, !list.every(p => p.s), photos.change).then(clear)}>{list.every(p => p.s) ? 'Not favourites' : 'Favourite'}</Act>
            <Act icon="folder" onPress={() => setDialog('album')}>Album</Act>
            <Act icon="tag" onPress={() => setDialog('tag')}>Tag</Act>
            {canShare && <Act icon="share" onPress={() => share(list)}>Share</Act>}
            <Act icon="down" onPress={() => save(list)}>Download</Act>
            <Act icon="box" onPress={() => putAway(list, choice.only !== 'archived', photos.reload).then(clear)}>{choice.only === 'archived' ? 'Put back' : 'Put away'}</Act>
            <Act icon="bin" onPress={() => bin(list, photos.reload).then(clear)}>Delete</Act>
          </span>
        </div>
      )}
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog === 'album' ? <AddTo refs={refs} title={plural(picked.size, 'item')} onDone={() => {
          more.reload();
          clear();
        }} /> : dialog === 'tag' ? <TagFiles refs={refs} title={plural(picked.size, 'item')} onDone={clear} /> : null}
      </DialogContainer>
      {view && at >= 0 && !photos.loading && photos.total > 0 && <Viewer photos={photos} at={Math.min(at, photos.total - 1)} setAt={i => look(i, true)} onClose={close} />}
    </div>
  );
}

const Cover = ({p, side = 320}: {p: Photo; side?: number}) => <img src={small(p, side)} alt="" loading="lazy" decoding="async" onError={e => {
  e.currentTarget.style.visibility = 'hidden';
}} />;

/** This day in other years. */
function Memories({years}: {years: Memory[]}) {
  return (
    <section className="fu-phpast" aria-label="On this day">
      {years.map(y => {
        let href = `/photos?day=${y.day}`;
        return (
          <a key={y.day} href={href} onClick={e => go(e, href)}>
            <Cover p={y.cover} side={640} />
            <span><b>{y.ago === 1 ? 'A year ago' : `${y.ago} years ago`}</b>{plural(y.count, 'photo')}</span>
          </a>
        );
      })}
    </section>
  );
}

/** The people, places or albums, each with a photo. */
function Shelf({show, more}: {show: string; more: Explore | undefined}) {
  let [q, setQ] = useState('');
  let all: Group[] = (more as any)?.[show] || [];
  let shown = useMemo(() => all.filter(g => g.name.toLowerCase().includes(q.trim().toLowerCase())), [all, q]);
  if (!more) {
    return <p className="fu-muted" role="status">Looking…</p>;
  }
  if (!all.length) {
    let say: Record<string, [ReactNode, string, string]> = {
      people: ['Nobody has a name yet. Name a face once, and Fusion finds them in every photo.', '/people', 'Name faces'],
      places: ['None of your photos say where they were taken. A phone’s camera does when it’s allowed to know where it is.', '/photos', 'All photos'],
      albums: ['An album is a collection with photos in it. Pick some photos, then press Album.', '/photos', 'Pick photos']
    };
    let [text, href, label] = say[show] || say.albums;
    return <div className="fu-phnone"><p>{text}</p><Act main href={href}>{label}</Act></div>;
  }
  let hrefOf = (g: Group) => (show === 'people' ? `/photos?person=${encodeURIComponent(g.name)}` : show === 'places' ? `/photos?place=${encodeURIComponent(g.key!)}` : `/photos?album=${g.id}`);
  return (
    <>
      {all.length > 12 && <input className="fu-input" type="search" aria-label={`Find in ${show}`} placeholder="Find one" value={q} onChange={e => setQ(e.target.value)} />}
      <ul className="fu-phshelf" data-round={show === 'people' || undefined}>
        {shown.map(g => (
          <li key={g.key || g.id || g.name}>
            <a href={hrefOf(g)} onClick={e => go(e, hrefOf(g))}>
              {g.face ? <img src={g.face} alt="" loading="lazy" /> : <Cover p={g.cover} />}
              <b>{g.name}</b><span>{plural(g.count, 'photo')}</span>
            </a>
          </li>
        ))}
      </ul>
    </>
  );
}

function Nothing({any, choice}: {any: boolean; choice: Choice}) {
  if (any) {
    return (
      <div className="fu-phnone">
        <p>{choice.q ? 'No photo looks like that yet. Fusion looks at new photos in the background, so try again later, or use other words.' : choice.only === 'starred' ? 'No favourites yet. Open a photo and press the heart.' : 'Nothing here.'}</p>
        <Act href="/photos">All photos</Act>
      </div>
    );
  }
  return (
    <div className="fu-phnone">
      <Line name="picture" size={48} />
      <h2>Your photos, on your own computer</h2>
      <p>Add some from this computer, or bring everything over from Google Photos or Apple Photos. The dates, places and albums come with them.</p>
      <div className="fu-phacts">
        <Act icon="add" main onPress={() => pickFiles()}>Add photos</Act>
        <Act href="/capture/google-photos">From Google Photos</Act>
        <Act href="/capture/photos">From Apple Photos</Act>
        <Act icon="phone" href="/capture/phone">From your phone</Act>
      </div>
    </div>
  );
}

export default PhotosPage;
