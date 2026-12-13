// Mood and mentions: the tone of the conversation line by line, emotions and sounds SenseVoice hears, and
// what's mentioned (people, places, money, dates, occasions...), each with its emoji. Picking one plays it.
import {useMemo} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import {Badge} from '@react-spectrum/s2/Badge';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../../api';
import {clock, plural} from '../../format';
import {useJob} from '../../jobs';
import {Diverging} from '../../components/Charts';
import {JobProgress} from '../../components/bits';
import {Loading, Section} from '../../components/Page';

export interface LineInfo {
  idx: number;
  t0: number;
  speaker: string | null;
  sentiment: number | null;
  sentiment_emoji: string;
  emotion: string | null;
  emotion_emoji: string;
  events: {event: string; emoji: string}[];
  mentions: {kind: string; text: string; emoji: string; start: number; end: number}[];
}

export interface Analysis {
  lines: LineInfo[];
  average: number | null;
  by_speaker: {speaker: string; average: number; emoji: string}[];
  mentioned: {kind: string; label: string; emoji: string; items: {text: string; count: number}[]}[];
  emotions: {emotion: string; emoji: string; lines: number}[];
  sounds: {event: string; emoji: string; lines: number}[];
  listened: boolean;
  sensevoice: boolean;
}

export function useAnalysis(fileId: number, tick: number) {
  return useApi<Analysis>(`/api/files/${fileId}/lines?v=${tick}`);
}

export function Insights({fileId, analysis, onSeek, onChanged}: {fileId: number; analysis: ReturnType<typeof useAnalysis>; onSeek: (t: number) => void; onChanged: () => void}) {
  let job = useJob(j => {
    if (j.status === 'done') {
      onChanged();
    }
  });
  let a = analysis.data;
  let buckets = useMemo(() => {
    if (!a?.lines.length) {
      return [];
    }
    // the conversation in about 40 slices: average tone of each
    let n = Math.min(40, a.lines.length);
    let size = Math.ceil(a.lines.length / n);
    let out = [];
    for (let i = 0; i < a.lines.length; i += size) {
      let part = a.lines.slice(i, i + size);
      let vals = part.map(l => l.sentiment || 0);
      out.push({label: clock(part[0].t0), value: vals.reduce((x, y) => x + y, 0) / vals.length, detail: plural(part.length, 'line')});
    }
    return out;
  }, [a]);
  if (!a) {
    return <Loading />;
  }
  let first = (pred: (l: LineInfo) => boolean) => a.lines.find(pred)?.t0;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 32})}>
      <Section title="Tone through the conversation"
        description={`Average ${a.average == null ? '—' : (a.average > 0 ? '+' : '') + a.average.toFixed(2)} (from -1 to +1). Read from the words: VADER for English and translations, a word list for Roman Urdu.`}>
        <Diverging data={buckets} valueLabel="tone" height={180} />
        <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap'})}>
          {a.by_speaker.map(s => (
            <span key={s.speaker} className={style({font: 'ui', display: 'inline-flex', gap: 8, alignItems: 'center'})}>
              <span role="img" aria-label="tone">{s.emoji}</span> {s.speaker} <span className={style({color: 'neutral-subdued'})}>{(s.average > 0 ? '+' : '') + s.average.toFixed(2)}</span>
            </span>
          ))}
        </div>
      </Section>
      <Section title="Emotions and sounds" description="SenseVoice listens to each line's audio for emotion (happy, sad, angry...) and sounds (laughter, applause, music, crying).">
        {a.listened ? (
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
            {[...a.emotions.map(e => ({key: e.emotion, emoji: e.emoji, n: e.lines})), ...a.sounds.map(e => ({key: e.event, emoji: e.emoji, n: e.lines}))].map(e => (
              <Button key={e.key} variant="secondary" size="S" onPress={() => {
                let t = first(l => l.emotion === e.key || l.events.some(x => x.event === e.key));
                if (t != null) {
                  onSeek(t);
                }
              }}>
                <Text>{e.emoji} {e.key} · {plural(e.n, 'line')}</Text>
              </Button>
            ))}
            {!a.emotions.length && !a.sounds.length && <span className={style({font: 'body-sm'})}>Calm throughout: nothing but neutral speech.</span>}
          </div>
        ) : (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'start'})}>
            <Button variant="secondary" isPending={job.running} onPress={() => job.start(() => post(`/api/files/${fileId}/listen`))}>
              {a.sensevoice ? 'Listen for emotions and sounds' : 'Get SenseVoice and listen (240 MB, once)'}
            </Button>
            <JobProgress job={job} title="Listening" onCancel={job.cancel} />
          </div>
        )}
      </Section>
      <Section title="Mentioned" description="People, places, money, dates, occasions and more, found by rules for Roman Urdu and English. The Entities workflow on the AI tab goes deeper.">
        {!a.mentioned.length && <p className={style({font: 'body-sm', color: 'neutral-subdued'})}>Nothing found.</p>}
        <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], md: ['1fr', '1fr'], xl: ['1fr', '1fr', '1fr']}, gap: 24})}>
          {a.mentioned.map(g => (
            <div key={g.kind} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
              <h3 className={style({font: 'heading-sm', margin: 0})}><span role="img" aria-hidden>{g.emoji}</span> {g.label}</h3>
              <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
                {g.items.map(it => (
                  <button key={it.text} type="button" className={chip}
                    onClick={() => {
                      let t = first(l => l.mentions.some(m => m.kind === g.kind && m.text.toLowerCase() === it.text.toLowerCase()));
                      if (t != null) {
                        onSeek(t);
                      }
                    }}
                    title={`Play where “${it.text}” is first mentioned`}>
                    {it.text} {it.count > 1 && <Badge variant="neutral" size="S">{it.count}</Badge>}
                  </button>
                ))}
              </div>
            </div>
          ))}
        </div>
      </Section>
    </div>
  );
}

const chip = style({
  display: 'inline-flex',
  alignItems: 'center',
  gap: 4,
  font: 'ui-sm',
  paddingX: 12,
  paddingY: 4,
  borderRadius: 'full',
  borderWidth: 1,
  borderStyle: 'solid',
  borderColor: 'gray-300',
  backgroundColor: 'base',
  color: 'neutral',
  cursor: 'pointer'
});
