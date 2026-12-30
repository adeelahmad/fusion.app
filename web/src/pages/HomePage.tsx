// / - the front page: the logo, one box, and little else. Under the box, what you searched for last (or, before there
// is any of that, searches that show what the box can do), one line when something waits for you, and the first things to do.
import {useState} from 'react';
import {useApi} from '../api';
import {plural} from '../format';
import {BriefingOnHome} from '../briefing/BriefingOnHome';
import {NightLine} from '../components/Night';
import {Welcome, welcomeDismissed} from '../components/Welcome';
import {NoticedOnHome} from '../noticed/Noticed';
import {BirthdaysOnHome} from '../people/BirthdaysOnHome';
import {useReview} from '../review/model';
import {findHref, Suggestion} from '../search/model';
import {SearchBox} from '../search/SearchBox';
import {TodosOnHome} from './TodoLines';
import {go, PHONE, useMedia} from '../shell/Shell';
import {FusionMark} from '../ui/FusionMark';
import {talkAbout} from '../listen/HearMenu';

const IDEAS: [string, string][] = [
  ['Pictures from this month', findHref('', {type: 'picture', when: 'month'})],
  ['Email with an invoice', findHref('invoice', {type: 'email'})],
  ['Recordings over 20 minutes', findHref('', {type: 'recording', min: '20'})]
];

export default function HomePage() {
  let phone = useMedia(PHONE);
  let kinds = useApi<{kinds: {kind: string; count: number}[]}>('/api/resources/kinds');
  let recent = useApi<{suggestions: Suggestion[]}>('/api/search/complete?q=&limit=3');
  let [hideWelcome, setHideWelcome] = useState(welcomeDismissed);
  let review = useReview();
  let waiting = review.data?.total || 0;
  let empty = !!kinds.data && !kinds.data.kinds.some(k => k.count);
  let last = (recent.data?.suggestions || []).filter(s => s.kind === 'recent').slice(0, 3);
  let chips: [string, string][] = last.length ? last.map(s => [s.text, findHref(s.q)]) : IDEAS;
  let links: [string, string][] = [['Chats', '/chats'], ['Talk', '/chats#talk'], ['Graph', '/graph'], ['Scenes', '/scenes'], ['Advanced search', '/find/advanced'], ['Dashboard', '/dashboard'], ['All features', '/more']];
  return (
    <div className="fu-home">
      <h1 className="fu-homelogo"><FusionMark size={phone ? 64 : 96} /><span>Fusion</span></h1>
      <SearchBox big autoFocus={!phone} />
      {recent.data && (
        <div className="fu-homechips" role="group" aria-label={last.length ? 'Your last searches' : 'Searches to try'}>
          {chips.map(([label, href]) => <a key={href} href={href} onClick={e => go(e, href)}>{label}</a>)}
        </div>
      )}
      <nav className="fu-homelinks" aria-label="More ways to find things">
        {links.map(([label, href]) => <a key={href} href={href} onClick={e => {
          if (label === 'Talk' && !e.metaKey && !e.ctrlKey) {
            e.preventDefault();
            talkAbout();
          } else {
            go(e, href);
          }
        }}>{label}</a>)}
      </nav>
      {waiting > 0 && (
        <a className="fu-homewaiting" href="/review" onClick={e => go(e, '/review')}>{`${plural(waiting, 'thing')} to review`}</a>
      )}
      <BriefingOnHome />
      <BirthdaysOnHome />
      <NightLine />
      <TodosOnHome />
      {!empty && <NoticedOnHome />}
      {empty && !hideWelcome && <div className="fu-homewelcome"><Welcome onDismiss={() => setHideWelcome(true)} /></div>}
    </div>
  );
}
