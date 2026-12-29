// The one place files are dropped or picked: a page that takes a drop anywhere on it (`DropPage`), and the box that
// says so and opens the system's own picker (`DropArea`). What happens to the files is whoever uses it says.
import {ReactNode, useRef, useState} from 'react';
import {Line} from '../shell/icons';
import {filesOf, pickFiles} from './add';
import './droparea.css';

type Give = (files: File[]) => unknown;

/** Files dragged over something and let go there; dragging text or a link does nothing. */
function useDrop(onFiles: Give, onError?: (e: unknown) => void) {
  let [over, setOver] = useState(false);
  let depth = useRef(0);
  let files = (e: React.DragEvent) => [...e.dataTransfer.types].includes('Files');
  return {
    over,
    on: {
      onDragEnter: (e: React.DragEvent) => files(e) && setOver(++depth.current > 0),
      onDragLeave: (e: React.DragEvent) => files(e) && setOver(--depth.current > 0),
      onDragOver: (e: React.DragEvent) => files(e) && e.preventDefault(),
      onDrop: (e: React.DragEvent) => {
        if (!files(e)) {
          return;
        }
        e.preventDefault();
        depth.current = 0;
        setOver(false);
        filesOf(e.dataTransfer).then(f => (f.length ? onFiles(f) : undefined)).catch(onError);
      }
    }
  };
}

/** Files dropped anywhere on what's inside, folders too. `label` covers it while they're held over it. */
export function DropPage({onFiles, onError, label, children}: {onFiles: Give; onError?: (e: unknown) => void; label: string; children: ReactNode}) {
  let d = useDrop(onFiles, onError);
  return <div className="fu-droppage" data-over={d.over || undefined} data-label={label} {...d.on}>{children}</div>;
}

/** The box that's always there: a press opens the picker, and it takes a drop itself where the page doesn't. */
export function DropArea({onFiles, label, children, page}: {onFiles: Give; label: string; children?: ReactNode; page?: boolean}) {
  let d = useDrop(onFiles);
  return (
    <div className="fu-droparea" data-over={d.over || undefined} {...(page ? {} : d.on)}>
      <button type="button" onClick={() => pickFiles(onFiles)}><Line name="add" /><span>{label}</span></button>
      {children}
    </div>
  );
}
