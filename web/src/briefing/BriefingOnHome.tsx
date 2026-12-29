// Home's card for the briefing of the time of day (ADR-200): what's in it, in a few words, and Listen.
import {Act} from '../place/parts';
import {long, named, useBriefing} from './model';
import './briefing.css';

export function BriefingOnHome() {
  let {data: b} = useBriefing();
  // (nothing to say: nothing here)
  if (!b || !b.sections.some(s => s.items.length)) {
    return null;
  }
  let href = `/briefing?when=${b.when}`;
  return (
    <section className="fu-homebrief" aria-label={`${named(b.when)} briefing`}>
      <div><h2>{`${named(b.when)} briefing`}</h2><p>{`${b.short} ${long(b.seconds).replace(/^./, c => c.toUpperCase())} to hear.`}</p></div>
      <Act main icon="play" href={`${href}&play=1`}>Listen</Act>
      <Act href={href}>Read</Act>
    </section>
  );
}
