// Stop words: the little words left out of the words a search must find, of word clouds and of the names the graph
// picks out. English and Roman Urdu are built in; add your own, take back built-in ones you want counted, and say
// where they apply. Each change is saved as it's made.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox, CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Tag, TagGroup} from '@react-spectrum/s2/TagGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {put, useApi} from '../api';

interface View {english: string[]; roman_urdu: string[]; not_names?: string[]; add: string[]; keep: string[]; use: string[]; uses: string[]}

const USE_LABEL: Record<string, string> = {
  search: 'Searches (they needn’t be found)', clouds: 'Word clouds', graph: 'Names the graph picks out'
};

export function StopWords() {
  let res = useApi<View>('/api/stopwords');
  let [word, setWord] = useState('');
  let v = res.data;
  let save = async (body: Record<string, unknown>) => {
    try {
      res.setData(await put<View>('/api/stopwords', body));
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  if (!v) {
    return null;
  }
  let keep = new Set(v.keep);
  let builtIn = (label: string, words: string[]) => (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <span className={style({font: 'ui-sm', fontWeight: 'bold'})}>{label}</span>
      <div className={style({display: 'flex', flexWrap: 'wrap', gap: 4})}>
        {words.map(w => (
          <button key={w} type="button" aria-pressed={!keep.has(w)} title={keep.has(w) ? 'Counted: press to leave it out again' : 'Left out: press to count it'}
            onClick={() => save(keep.has(w) ? {leave_out: w} : {count: w})} className={chip({isOff: keep.has(w)})}>{w}</button>
        ))}
      </div>
    </div>
  );
  return (
    <div id="stop-words" className={style({display: 'flex', flexDirection: 'column', gap: 16, paddingY: 16})}>
      <div>
        <h3 className={style({font: 'title', margin: 0})}>Stop words</h3>
        <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>
          Little words like “the”, “hai”, “ka” that say nothing on their own. In a cloud, pick a word to leave it out too.
        </p>
      </div>
      <CheckboxGroup label="Leave them out of" orientation="horizontal" value={v.use} onChange={use => save({use})}>
        {v.uses.map(u => <Checkbox key={u} value={u}>{USE_LABEL[u] || u}</Checkbox>)}
      </CheckboxGroup>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <TagGroup label="Yours" onRemove={keys => save({add: v.add.filter(w => !keys.has(w))})}
          renderEmptyState={() => 'None yet'}>
          {v.add.map(w => <Tag key={w} id={w}>{w}</Tag>)}
        </TagGroup>
        <form className={style({display: 'flex', gap: 8, alignItems: 'end'})} onSubmit={e => {
          e.preventDefault();
          if (word.trim()) {
            save({leave_out: word});
            setWord('');
          }
        }}>
          <TextField label="Add" placeholder="acha, matlab, basically" value={word} onChange={setWord} styles={style({width: 280})} />
          <Button type="submit" variant="secondary" isDisabled={!word.trim()}>Add</Button>
        </form>
      </div>
      <Disclosure>
        <DisclosureTitle>{`Built in (${v.english.length + v.roman_urdu.length + (v.not_names?.length ?? 0)}${v.keep.length ? `, ${v.keep.length} counted` : ''})`}</DisclosureTitle>
        <DisclosurePanel>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <p className={style({font: 'body-xs', color: 'neutral-subdued', margin: 0})}>Press a word to count it after all (it’s struck through then); press again to leave it out.</p>
            {builtIn('English', v.english)}
            {builtIn('Roman Urdu', v.roman_urdu)}
            {v.not_names?.length ? builtIn('Never names (graph only)', v.not_names) : null}
          </div>
        </DisclosurePanel>
      </Disclosure>
    </div>
  );
}

const chip = style({
  font: 'ui-xs',
  color: {default: 'neutral', isOff: 'neutral-subdued'},
  textDecorationLine: {default: 'none', isOff: 'line-through'},
  backgroundColor: {default: 'gray-100', isOff: 'transparent'},
  borderWidth: 1,
  borderStyle: 'solid',
  borderColor: {default: 'transparent', isOff: 'gray-300'},
  borderRadius: 'full',
  paddingX: 8,
  paddingY: 2,
  cursor: 'pointer'
});
