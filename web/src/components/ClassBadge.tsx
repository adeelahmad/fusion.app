// What a recording is: a conversation, speech and music mixed, or music (and, while it's hidden, a duplicate). Each
// has its colour and its dot, and always its name beside them (never colour alone). Music is kept out of the
// library: it has its own page; a hidden duplicate too (Duplicates).

export type RecordingClass = 'conversation' | 'mixed' | 'music' | 'duplicate';

export const CLASS_LABEL: Record<RecordingClass, string> = {conversation: 'Conversation', mixed: 'Mixed', music: 'Music', duplicate: 'Duplicate'};
export const CLASS_HELP: Record<RecordingClass, string> = {
  conversation: 'Speech: in the library, search, people and the graph.',
  mixed: 'Speech with music: in the library like a conversation, marked so you can tell.',
  music: 'Music: kept out of the library, search, people and the graph. Listed under Settings > Music.',
  duplicate: 'Hidden as a duplicate of another recording: kept out of the library, search, people and the graph. Listed under Duplicates, where it can be put back.'
};

export function classOf(value: string | null | undefined): RecordingClass {
  return value === 'mixed' || value === 'music' || value === 'duplicate' ? value : 'conversation';
}

export function ClassBadge({value, title}: {value: string | null | undefined; title?: string}) {
  let c = classOf(value);
  return <span className="fu-class" data-class={c} title={title || CLASS_HELP[c]}>{CLASS_LABEL[c]}</span>;
}
