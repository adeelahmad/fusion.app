// /check - quick checks by hand, each by a small model on this computer: what a workflow's steps do with a file, done
// with something you paste. Nothing is kept (ADR-179).
import {useState} from 'react';
import {PlacePage} from '../place/parts';
import {Pills} from '../ui/fusion';
import {AskTab} from './AskTab';
import {CompareTab, ToneTab} from './CompareTab';
import {DrawTab} from './DrawTab';
import {PhotoTab} from './PhotoTab';
import '../make/make.css';
import '../capture/live.css';
import './check.css';

const TABS = {ask: ['Ask questions', AskTab], compare: ['Compare two things', CompareTab], photo: ['Passport photo', PhotoTab], tone: ['Tone', ToneTab], draw: ['Draw and guess', DrawTab]} as const;
type Tab = keyof typeof TABS;

export default function CheckPage() {
  let [tab, setTab] = useState<Tab>(() => {
    let t = new URLSearchParams(window.location.search).get('tab') || '';
    return t in TABS ? t as Tab : 'ask';
  });
  let Here = TABS[tab][1];
  return (
    <PlacePage title="Check" lead="Ask about a text, picture or sound, compare two things, or check a passport photo. It’s read on this computer and not kept.">
      <div>
        <div className="fu-makewhat">
          <Pills label="What to check" value={tab} options={Object.entries(TABS).map(([id, t]) => [id, t[0]])} onChange={t => {
            setTab(t as Tab);
            window.history.replaceState(null, '', t === 'ask' ? '/check' : `/check?tab=${t}`);
          }} />
        </div>
        <Here />
      </div>
    </PlacePage>
  );
}
