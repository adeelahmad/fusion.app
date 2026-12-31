// Markdown from the AI (summaries, reports, answers) as React elements: no HTML is injected (a formula's is KaTeX's own). Citations like
// [#12 @ 00:03:10] become links that open that recording at that moment.
import {Fragment, ReactNode} from 'react';
import {Link} from '@react-spectrum/s2/Link';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {parseStamp} from '../format';
import {Formula} from './Formula';

// (@react-spectrum/ai 0.5.2's prose macro doesn't build, so the typography is set per element here)
const S = {
  root: style({font: 'body', color: 'neutral', display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0, overflowWrap: 'anywhere'}),
  h2: style({font: 'title-lg', marginTop: 12, marginBottom: 0}),
  h3: style({font: 'title', marginTop: 8, marginBottom: 0}),
  h4: style({font: 'heading-sm', marginTop: 8, marginBottom: 0}),
  p: style({font: 'body', margin: 0}),
  list: style({font: 'body', marginY: 0, paddingStart: 24, display: 'flex', flexDirection: 'column', gap: 4}),
  code: style({font: 'code-sm', backgroundColor: 'gray-100', borderRadius: 'sm', paddingX: 4}),
  pre: style({font: 'code-sm', backgroundColor: 'gray-100', borderRadius: 'lg', padding: 12, overflowX: 'auto', margin: 0, whiteSpace: 'pre-wrap'}),
  quote: style({font: 'body', margin: 0, paddingStart: 12, borderStartWidth: 4, borderStyle: 'solid', borderColor: 'gray-300', color: 'neutral-subdued'}),
  table: style({borderCollapse: 'collapse', font: 'body-sm'}),
  th: style({textAlign: 'start', fontWeight: 'bold', paddingY: 4, paddingEnd: 16, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-300'}),
  td: style({paddingY: 4, paddingEnd: 16, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'}),
  hr: style({borderWidth: 0, borderTopWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', marginY: 8, width: 'full'})
};

const CITE = /\[#(\d+)(?:\s*@\s*(\d{1,2}:\d{2}(?::\d{2})?))?\]/;
const INLINE = /(`[^`]+`)|(\*\*[^*]+\*\*|__[^_]+__)|(\*[^*\s][^*]*\*|_[^_\s][^_]*_)|(\[[^\]]+\]\((?:https?:\/\/|\/)[^)\s]+\))|(\[#\d+(?:\s*@\s*\d{1,2}:\d{2}(?::\d{2})?)?\])|(https?:\/\/[^\s)]+)|(\\\(.+?\\\)|\\\[.+?\\\]|\$\$[^$]+\$\$)/;

export function citationHref(id: string | number, t?: string | null) {
  let secs = t ? parseStamp(t) : null;
  return `/file/${id}${secs != null ? `?t=${secs}` : ''}`;
}

export function inline(text: string, key = 0): ReactNode[] {
  let out: ReactNode[] = [];
  let rest = text;
  let k = key;
  while (rest) {
    let m = INLINE.exec(rest);
    if (!m) {
      out.push(rest);
      break;
    }
    if (m.index > 0) {
      out.push(rest.slice(0, m.index));
    }
    let token = m[0];
    if (m[1]) {
      out.push(<code key={k++} className={S.code}>{token.slice(1, -1)}</code>);
    } else if (m[2]) {
      out.push(<strong key={k++}>{inline(token.slice(2, -2), k * 100)}</strong>);
    } else if (m[3]) {
      out.push(<em key={k++}>{inline(token.slice(1, -1), k * 100)}</em>);
    } else if (m[4]) {
      let lm = /^\[([^\]]+)\]\(([^)\s]+)\)$/.exec(token)!;
      let external = /^https?:/.test(lm[2]);
      out.push(<Link key={k++} href={lm[2]} target={external ? '_blank' : undefined} rel={external ? 'noreferrer' : undefined}>{lm[1]}</Link>);
    } else if (m[5]) {
      let cm = CITE.exec(token)!;
      out.push(
        <Link key={k++} href={citationHref(cm[1], cm[2])} isQuiet>
          {`#${cm[1]}${cm[2] ? ' @ ' + cm[2] : ''}`}
        </Link>
      );
    } else if (m[6]) {
      out.push(<Link key={k++} href={token} target="_blank" rel="noreferrer">{token}</Link>);
    } else if (m[7]) {
      out.push(<Formula key={k++} tex={token.slice(2, -2).trim()} block={token[1] !== '('} />);
    }
    rest = rest.slice(m.index + token.length);
  }
  return out;
}

interface ListItem {
  text: string;
  checked: boolean | null;
  children: ListBlock | null;
}
interface ListBlock {
  ordered: boolean;
  items: ListItem[];
}

const LIST = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;

function parseList(lines: string[], start: number): [ListBlock, number] {
  let first = LIST.exec(lines[start])!;
  let indent = first[1].length;
  let block: ListBlock = {ordered: /\d/.test(first[2]), items: []};
  let i = start;
  while (i < lines.length) {
    let m = LIST.exec(lines[i]);
    if (m && m[1].length === indent) {
      let text = m[3];
      let checked: boolean | null = null;
      let task = /^\[([ xX])\]\s+(.*)$/.exec(text);
      if (task) {
        checked = task[1] !== ' ';
        text = task[2];
      }
      block.items.push({text, checked, children: null});
      i++;
    } else if (m && m[1].length > indent) {
      let [child, next] = parseList(lines, i);
      let last = block.items[block.items.length - 1];
      if (last) {
        last.children = child;
      }
      i = next;
    } else if (!m && lines[i].trim() && /^\s+/.test(lines[i]) && block.items.length) {
      block.items[block.items.length - 1].text += ' ' + lines[i].trim(); // a wrapped line
      i++;
    } else {
      break;
    }
  }
  return [block, i];
}

function renderList(block: ListBlock, key: number): ReactNode {
  let items = block.items.map((it, i) => (
    <li key={i} style={it.checked !== null ? {listStyle: 'none'} : undefined}>
      {it.checked !== null && <input type="checkbox" checked={it.checked} readOnly aria-label={it.checked ? 'done' : 'to do'} style={{display: 'inline-block', margin: '0 8px 0 -20px'}} />}
      {inline(it.text)}
      {it.children && renderList(it.children, i)}
    </li>
  ));
  return block.ordered ? <ol key={key} className={S.list}>{items}</ol> : <ul key={key} className={S.list}>{items}</ul>;
}

function cells(row: string) {
  return row.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map(c => c.trim());
}

export function Markdown({text, className}: {text: string; className?: string}) {
  let lines = (text || '').replace(/\r\n/g, '\n').split('\n');
  let blocks: ReactNode[] = [];
  let i = 0;
  let k = 0;
  while (i < lines.length) {
    let line = lines[i];
    if (!line.trim()) {
      i++;
      continue;
    }
    if (/^```/.test(line)) {
      let body: string[] = [];
      i++;
      while (i < lines.length && !/^```/.test(lines[i])) {
        body.push(lines[i++]);
      }
      i++;
      blocks.push(<pre key={k++} className={S.pre}><code>{body.join('\n')}</code></pre>);
      continue;
    }
    // a formula on lines of its own
    let opens = /^\s*(\\\[|\$\$)\s*$/.exec(line);
    let ends = opens ? lines.findIndex((l, j) => j > i && l.trim() === (opens![1] === '$$' ? '$$' : '\\]')) : -1;
    if (ends > 0) {
      blocks.push(<Formula key={k++} tex={lines.slice(i + 1, ends).join('\n')} block />);
      i = ends + 1;
      continue;
    }
    let h = /^(#{1,6})\s+(.*)$/.exec(line);
    if (h) {
      let level = Math.min(6, h[1].length + 1); // the page has the h1
      let Tag = `h${level}` as 'h2';
      blocks.push(<Tag key={k++} className={level <= 2 ? S.h2 : level === 3 ? S.h3 : S.h4}>{inline(h[2])}</Tag>);
      i++;
      continue;
    }
    if (/^\s*(?:(?:-\s*){3,}|(?:\*\s*){3,}|(?:_\s*){3,})$/.test(line)) {
      blocks.push(<hr key={k++} className={S.hr} />);
      i++;
      continue;
    }
    if (/^\s*\|/.test(line) && i + 1 < lines.length && /^\s*\|?\s*:?-{2,}/.test(lines[i + 1])) {
      let head = cells(line);
      i += 2;
      let rows: string[][] = [];
      while (i < lines.length && /^\s*\|/.test(lines[i])) {
        rows.push(cells(lines[i++]));
      }
      blocks.push(
        <div key={k++} className={style({overflowX: 'auto'})}>
          <table className={S.table}>
            <thead><tr>{head.map((c, j) => <th key={j} className={S.th}>{inline(c)}</th>)}</tr></thead>
            <tbody>{rows.map((r, j) => <tr key={j}>{r.map((c, n) => <td key={n} className={S.td}>{inline(c)}</td>)}</tr>)}</tbody>
          </table>
        </div>
      );
      continue;
    }
    if (/^>\s?/.test(line)) {
      let body: string[] = [];
      while (i < lines.length && /^>\s?/.test(lines[i])) {
        body.push(lines[i++].replace(/^>\s?/, ''));
      }
      blocks.push(<blockquote key={k++} className={S.quote}>{inline(body.join(' '))}</blockquote>);
      continue;
    }
    if (LIST.test(line)) {
      let [block, next] = parseList(lines, i);
      blocks.push(renderList(block, k++));
      i = next;
      continue;
    }
    let para: string[] = [];
    while (i < lines.length && lines[i].trim() && !LIST.test(lines[i]) && !/^(#{1,6}\s|```|>|\s*\|)/.test(lines[i])) {
      para.push(lines[i++].trim());
    }
    if (!para.length) {
      para.push(lines[i++]);
    }
    blocks.push(<p key={k++} className={S.p}>{para.map((p, j) => <Fragment key={j}>{j > 0 && ' '}{inline(p, j * 1000)}</Fragment>)}</p>);
  }
  return <div className={(className ? className + ' ' : '') + S.root}>{blocks}</div>;
}
