// Paging for a list of recordings (search, a collection): how many a page holds, the pages by number around this
// one (the first and last always there), and where this page sits in the whole.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import ChevronLeft from '@react-spectrum/s2/icons/ChevronLeft';
import ChevronRight from '@react-spectrum/s2/icons/ChevronRight';

export const PER_PAGE = [20, 50, 100, 200];

/** The page numbers to show: the first, the last, and two either side of this one, gaps as null. */
export function pageNumbers(page: number, pages: number): (number | null)[] {
  let want = new Set([1, pages, page - 2, page - 1, page, page + 1, page + 2].filter(n => n >= 1 && n <= pages));
  let out: (number | null)[] = [];
  let last = 0;
  for (let n of [...want].sort((a, b) => a - b)) {
    if (n > last + 1) {
      out.push(n === last + 2 ? last + 1 : null);  // one page missing: show it rather than a gap
    }
    out.push(n);
    last = n;
  }
  return out;
}

export function Pager({page, per, total, onPage, onPer, note}: {
  page: number; per: number; total: number;
  onPage: (page: number) => void; onPer: (per: number) => void;
  /** said after where this page sits ("3 h 20 min on this page") */
  note?: string;
}) {
  let pages = Math.max(1, Math.ceil(total / per));
  if (total <= PER_PAGE[0] && per <= PER_PAGE[0]) {
    return null;
  }
  let from = total ? (page - 1) * per + 1 : 0;
  let to = Math.min(total, page * per);
  return (
    <nav aria-label="Pages" className="fu-secfoot fu-pager">
      <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
        {`${from.toLocaleString()}–${to.toLocaleString()} of ${total.toLocaleString()}`}{note ? ` · ${note}` : ''}
      </span>
      <div className={style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap'})}>
        <ActionButton size="S" isQuiet isDisabled={page <= 1} onPress={() => onPage(page - 1)} aria-label="Previous page"><ChevronLeft /></ActionButton>
        {pageNumbers(page, pages).map((n, i) => n == null
          ? <span key={`gap${i}`} className={style({font: 'body-sm', color: 'neutral-subdued', paddingX: 4})} aria-hidden>…</span>
          : (
            <ActionButton key={n} size="S" isQuiet={n !== page} aria-current={n === page ? 'page' : undefined}
              aria-label={`Page ${n}`} onPress={() => n !== page && onPage(n)}>
              <Text>{n.toLocaleString()}</Text>
            </ActionButton>
          ))}
        <ActionButton size="S" isQuiet isDisabled={page >= pages} onPress={() => onPage(page + 1)} aria-label="Next page"><ChevronRight /></ActionButton>
        <Picker aria-label="Recordings a page" size="S" value={String(per)} onChange={k => onPer(Number(k))} styles={style({width: 128})}>
          {PER_PAGE.map(n => <PickerItem key={n} id={String(n)}>{`${n} a page`}</PickerItem>)}
        </Picker>
      </div>
    </nav>
  );
}

/** How many a page holds: the address's, else the last you chose (in this browser), else `fallback`. */
export function perPage(params: URLSearchParams, fallback: number): number {
  let v = Number(params.get('per'));
  if (PER_PAGE.includes(v)) {
    return v;
  }
  try {
    let kept = Number(localStorage.getItem('fu-per'));
    if (PER_PAGE.includes(kept)) {
      return kept;
    }
  } catch {
    // (no storage here)
  }
  return fallback;
}

export function rememberPer(n: number) {
  try {
    localStorage.setItem('fu-per', String(n));
  } catch {
    // (for this page only)
  }
}
