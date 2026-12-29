// Ask (ADR-016): questions about everything you've recorded, and, when you allow it, the web and folders on
// this computer. Pick the model, the sources and how deep to go; the AI shows each step, cites what it used,
// can write a report, and a question that stopped or failed goes on from its last step. Every conversation is kept.
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Link} from '@react-spectrum/s2/Link';
import {Button} from '@react-spectrum/s2/Button';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {useState} from 'react';
import {useApi, DocSummary} from '../api';
import {ago} from '../format';
import {AskPanel} from '../components/AskPanel';
import {AskSettings} from '../components/AskSettings';
import {useLocation} from '../router';
import {useIntent} from '../spotlight/intent';
import type {About} from '../listen/HearMenu';
import {Page, PageHeader, Section} from '../components/Page';
import {download} from '../download';

export default function AskPage() {
  let reports = useApi<DocSummary[]>('/api/docs?kind=report');
  let {params} = useLocation();
  let [version, setVersion] = useState(0);
  let [now, setNow] = useState<{text: string; n: number}>();
  let [talk, setTalk] = useState<{n: number; about: About[]}>();
  useIntent(['ask'], i => setNow({text: i.q || '', n: Date.now()}));
  useIntent(['talk'], i => setTalk({n: Date.now(), about: JSON.parse(i.about || '[]')}));
  return (
    <Page width="full">
      <PageHeader title="Ask" description="Questions about everything you've recorded, and the web or your folders when you allow them. The AI answers with the places it used, and does what you ask in Fusion: anything you can do in the app, you can ask for here."
        actions={
          <DialogTrigger>
            <Button variant="secondary">Sources and models</Button>
            <Dialog size="XL">
              <Heading slot="title">Ask: sources and models</Heading>
              <Content>
                <AskSettings onSaved={() => setVersion(v => v + 1)} />
              </Content>
            </Dialog>
          </DialogTrigger>
        } />
      <section className="fu-section" data-attn="high" aria-label="Conversation">
        <AskPanel key={version}
          height="calc(100vh - 340px)"
          suggestions={['When did we last talk about the launch, and what was decided?', 'How much did the renovation cost in the end?', 'Make a collection of everything about the garden', 'Turn on the pictures workflow', 'What’s running now, and how much memory does it use?']}
          onAnswered={() => reports.reload()} now={now} talk={talk} initial={params.get('q') || undefined} chat={Number(params.get('chat')) || undefined} with={params.get('with') || undefined} />
      </section>
      {!!reports.data?.length && (
        <Section title="Reports">
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            {reports.data.map(r => (
              <span key={r.id} className={style({font: 'body-sm'})}>
                <Link onPress={() => download(`/api/docs/${r.id}/download`)}>{r.title}</Link> <span className={style({color: 'neutral-subdued'})}>{ago(r.created)}</span>
              </span>
            ))}
          </div>
        </Section>
      )}
    </Page>
  );
}
