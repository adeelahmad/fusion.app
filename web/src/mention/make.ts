// What an @ can make from the words typed after it, in every box and in a note.
import {post} from '../api';
import type {LineIcon} from '../shell/icons';
import type {Found} from './find';

/** What @ can make when it isn't there yet, from the words typed. A new kind is a line here. */
export interface Make {kind: string; name: string; icon: LineIcon; make: (words: string) => Promise<Found>}
export const MAKES: Make[] = [
  {kind: 'todo', name: 'New to-do', icon: 'check', make: async words => {
    let t = await post('/api/todos', {text: words}) as {id: number; text: string};
    return {ref: `todo:${t.id}`, kind: 'todo', group: 'To-dos', name: t.text, detail: 'To-do', icon: 'check', href: `/todos/${t.id}`, path: `/todos/${t.id}`};
  }},
  {kind: 'event', name: 'New event', icon: 'calendar', make: async words => {
    let {event: e} = await post('/api/calendar/events', {words}) as {event: {id: string; ref: string}};
    let page = `/calendar?event=${e.id}`;
    return {ref: e.ref, kind: 'event', group: 'Events', name: words, detail: 'Event', icon: 'calendar', href: page, path: page};
  }},
  {kind: 'note', name: 'New note', icon: 'note', make: async words => {
    let n = await post('/api/my-notes', {title: words}) as {ref: string; title: string; href: string};
    return {ref: n.ref, kind: 'note', group: 'Notes', name: n.title, detail: 'Note', icon: 'note', href: n.href, path: n.href};
  }}
];
