// The questions of the Ask tab: as the form has them, as POST /api/decide takes them, and ready-made ones.
export type Kind = 'yes' | 'choice' | 'score';
export interface Level {key: string; about: string}
/** `ask`: what is asked, or for yes or no the statement that must be so. */
export interface Ask {id: number; name: string; kind: Kind; ask: string; threshold: number; answers: Level[]}
export interface Given {type: string; value?: boolean; noul?: number; choice?: string; score?: number; confidence: number; likely?: string[]; probabilities: Record<string, number>; model: string}

let next = 1;
export const newAsk = (kind: Kind, name = '', ask = '', answers: Level[] = [], threshold = 0.5): Ask => ({
  id: next++, name, kind, ask, threshold,
  answers: answers.length || kind === 'yes' ? answers : kind === 'choice' ? [{key: '', about: ''}, {key: '', about: ''}] : ['Low', 'Middling', 'High'].map(key => ({key, about: ''}))
});
const pairs = (o: Record<string, string>): Level[] => Object.entries(o).map(([key, about]) => ({key, about}));

export const nameOf = (a: Ask, n: number) => a.name.trim() || `Question ${n + 1}`;
export const ready = (a: Ask) => (a.kind === 'yes' ? !!a.ask.trim() : a.answers.filter(x => x.key.trim()).length > 1);

/** As the API takes them; those not filled in yet are left out. */
export function bodyOf(asks: Ask[]): Record<string, unknown> {
  let out: Record<string, unknown> = {};
  asks.forEach((a, n) => {
    if (!ready(a)) {
      return;
    }
    let name = nameOf(a, n);
    while (name in out) {
      name += ' (again)';
    }
    let answers = a.answers.filter(x => x.key.trim());
    out[name] = a.kind === 'yes' ? {type: 'noul', condition: a.ask, threshold: a.threshold}
      : a.kind === 'choice' ? {type: 'choice', instructions: a.ask, criteria: Object.fromEntries(answers.map(x => [x.key.trim(), x.about.trim() || null]))}
        : {type: 'score', instructions: a.ask, criteria: answers.map(x => (x.about.trim() ? `${x.key.trim()}: ${x.about.trim()}` : x.key.trim()))};
  });
  return out;
}

/** Back from JSON, as `bodyOf` writes it (or a request with `questions`). */
export function asksFrom(text: string): Ask[] {
  let v = JSON.parse(text);
  let all = v?.questions && typeof v.questions === 'object' ? v.questions : v;
  if (!all || typeof all !== 'object' || Array.isArray(all) || !Object.keys(all).length) {
    throw new Error('It must be a list of questions by name, like {"Urgent": {"type": "noul", "condition": "It can’t wait."}}.');
  }
  return Object.entries<any>(all).map(([name, q]) => {
    let ask = String(q?.instructions || q?.condition || q?.description || '');
    if (['noul', 'boolean', 'yes_no'].includes(q?.type)) {
      return newAsk('yes', name, ask, [], typeof q.threshold === 'number' ? q.threshold : 0.5);
    }
    let c = q?.criteria ?? q?.enum;
    let answers = Array.isArray(c) ? c.map((s: unknown) => {
      let [key, ...about] = String(s).split(': ');
      return {key, about: about.join(': ')};
    }) : Object.entries(c || {}).map(([key, about]) => ({key, about: String(about ?? '')}));
    if (answers.length < 2) {
      throw new Error(`“${name}” needs a type (noul, choice or score), and two or more answers unless it is a yes or no.`);
    }
    return newAsk(['score', 'integer'].includes(q?.type) ? 'score' : 'choice', name, ask, answers);
  });
}

/** `model`: the one that got these questions right when they were tried (29 December). */
export interface Preset {id: string; name: string; model: string; text: string; asks: () => Ask[]}
export const PRESETS: Preset[] = [
  {id: 'message', name: 'Sort a message', model: 'gliner', text: 'Hello, I was charged twice for my October order. Could you send one of the payments back today? I need it for the rent.', asks: () => [
    newAsk('choice', 'What it is about', 'What is this message about?', pairs({Money: 'a payment, bill, refund or price', 'Something broken': 'a thing or service that does not work', Delivery: 'where a parcel is or when it comes', Thanks: 'praise or a thank you'})),
    newAsk('yes', 'Urgent', 'The writer needs an answer today.'),
    newAsk('score', 'How serious', 'How serious is the problem for the writer?', pairs({Small: 'a question or a detail', Middling: 'annoying, but it can wait', Large: 'it costs them money or stops their day'}))
  ]},
  {id: 'answers', name: 'Does this answer it?', model: 'laya', text: 'Question: When does the library open on Saturday?\n\nPassage: The library is open from 9 to 18 on weekdays, and from 10 to 14 on Saturdays. It is closed on Sundays.', asks: () => [
    newAsk('yes', 'Answers the question', 'The passage answers the question.'),
    newAsk('score', 'How well', 'How well does the passage answer the question?', pairs({'Not at all': 'it is about something else', 'In part': 'it is about the same thing but leaves the answer out', 'In full': 'the answer is in it'}))
  ]},
  {id: 'draft', name: 'Check a draft', model: 'gliner', text: 'Hi Sam, thanks for the photos. Could you send me the one of the boat again, in full size, by Friday? The album goes to the printer on Monday. Best, Robin', asks: () => [
    newAsk('yes', 'Polite', 'The message is polite.'),
    newAsk('yes', 'Says what to do', 'The message asks the reader to do one clear thing.'),
    newAsk('yes', 'Says by when', 'The message gives a day or a time to do it by.')
  ]},
  {id: 'model', name: 'Which model should answer?', model: 'embeddinggemma', text: 'Compare these two rental contracts and tell me which one leaves me better protected if the landlord sells the house.', asks: () => [
    newAsk('choice', 'Send it to', 'Which model should do this task?', pairs({'A small model': 'a short, simple question or a rewrite', 'A large model': 'long reasoning, comparing, planning or code', 'A search': 'a fact that changes, such as news, prices or weather'}))
  ]},
  {id: 'picture', name: 'Sort a picture', model: 'auto', text: '', asks: () => [
    newAsk('choice', 'What it is', 'What is this a picture of?', pairs({'People': 'one or more people', 'Food': 'a meal or something to eat', 'An animal': 'a pet or a wild animal', 'A paper': 'a letter, receipt, form or screen full of text', 'A place': 'a landscape, a street or a building'})),
    newAsk('yes', 'Taken outdoors', 'The picture was taken outdoors.')
  ]}
];
