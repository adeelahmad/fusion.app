// The bar that says, on every page, that this computer is recording its cameras, microphones or screens.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {clock} from '../format';
import {navigate, useLocation} from '../router';
import {Btn} from '../ui/fusion';
import {tell, useRecorder} from './recorder';
import './capture.css';

const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};

/** Said on every page while the computer records, wherever the page is open. */
export function RecorderBar() {
  let s = useRecorder();
  let {pathname} = useLocation();
  if (!s || s.state === 'off' || pathname === '/capture/record') {
    return null;
  }
  return (
    <div className="fu-recbar" role="region" aria-label="Recording cameras and screens">
      <span className="fu-recdot" data-on={s.state === 'recording' || undefined} aria-hidden />
      <b role="status">{s.state === 'starting' ? 'Starting…' : s.state === 'paused' ? 'Paused' : s.here ? 'Recording' : 'Your computer is recording'}</b>
      <span className="fu-rectime">{clock(s.seconds)}</span>
      {s.here && <Btn onPress={() => navigate('/capture/record')}>Show</Btn>}
      {s.state === 'recording' && <Btn onPress={() => tell('pause').catch(oops)}>Pause</Btn>}
      {s.here && s.state === 'paused' && <Btn onPress={() => tell('resume').catch(oops)}>Go on</Btn>}
      <Btn primary onPress={() => tell('stop').catch(oops)}>Stop and save</Btn>
    </div>
  );
}
