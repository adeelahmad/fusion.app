// The line about birthdays on Home (ADR-193).
import {go} from '../shell/Shell';
import {away, called, useDates} from './dates';

/** On Home, in the week before: whose it is. Nothing otherwise. */
export function BirthdaysOnHome() {
  let {data} = useDates({days: 7});
  let all = data?.items || [];
  if (!all.length) {
    return null;
  }
  let first = all[0];
  let more = all.length - 1;
  let href = more ? '/birthdays' : `/birthdays/${first.id}`;
  return <a className="fu-homewaiting" href={href} onClick={e => go(e, href)}>{`${called(first)} is ${away(first.in_days).replace(/^./, c => c.toLowerCase())}${first.kind === 'birthday' && first.turns ? `. ${first.person} turns ${first.turns}` : ''}${more ? `, and ${more} more this week` : ''}`}</a>;
}
