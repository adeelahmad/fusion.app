// While a step of "Try everything" takes the person to another page: which step it is, how it went, and the way back.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {navigate} from '../router';
import {Act} from '../place/parts';
import {AWAY, HANDS} from './hands';
import {lastStep, mark, Mark, useTry} from './model';
import {PARTS} from './steps';
import './tryout.css';

export function TryBar({pathname}: {pathname: string}) {
  let t = useTry();
  if (!t.data?.open || pathname === '/try') {
    return null;
  }
  let s = [...PARTS, HANDS, AWAY].flatMap(p => p.steps).find(x => x.id === lastStep());
  let say = (how: Mark) => mark(s!.id, how).then(() => navigate('/try'), e => ToastQueue.negative(String(e?.message || e), {timeout: 7000}));
  return (
    <aside className="fu-trybar" aria-label="Try everything">
      <b>{s ? s.title : 'You’re with the Hartleys, an invented family'}</b>
      {s && <Act icon="check" onPress={() => say('works')}>Works</Act>}
      {s && <Act icon="close" onPress={() => say('broken')}>Doesn’t work</Act>}
      <Act href="/try">Back to the steps</Act>
    </aside>
  );
}
