// A finished version packaged for someone else to train or test on, on your terms (ADR-173): what stands in the way
// first (details, people who haven't said yes, what others wrote), then a zip kept on this computer.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {post} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {plural, size} from '../format';

interface Look {rows: number; left_out: number; masked: number; tasks: number; people: {name: string; rows: number}[]; stops: {what: string; say: string}[]}
interface Made {name: string; size: number; rows: number; tasks: number; left_out: number}

export default function GymDialog({slug, version}: {slug: string; version: number}) {
  let [consent, setConsent] = useState<Record<string, {yes: boolean; how: string}>>({});
  let [leave, setLeave] = useState(false);
  let [details, setDetails] = useState(false);
  let [rights, setRights] = useState(false);
  let [terms, setTerms] = useState({to: '', use_for: 'both', pass_on: false, credit: true, until: '', more: ''});
  let [look, setLook] = useState<Look | null>(null);
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let [made, setMade] = useState<Made | null>(null);
  let [asked, setAsked] = useState({details: false, rights: false});
  let at = `/api/datasets/${encodeURIComponent(slug)}/versions/${version}/gym`;
  let answers = JSON.stringify({consent, leave_out: leave, details_ok: details, rights});
  useEffect(() => {
    let live = true;
    let t = setTimeout(() => post<Look>(`${at}/look`, JSON.parse(answers)).then(l => {
      if (live) {
        setLook(l);
        setError('');
        // a question once asked stays on the page, so the answer can be taken back
        setAsked(a => ({details: a.details || l.stops.some(s => s.what === 'details'), rights: a.rights || l.stops.some(s => s.what === 'rights')}));
      }
    }, (e: any) => live && setError(e.message)), 300);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [at, answers]);
  let say = (name: string, v: Partial<{yes: boolean; how: string}>) => {
    setMade(null);
    setConsent({...consent, [name]: {...(consent[name] || {yes: false, how: ''}), ...v}});
  };
  let term = (v: Partial<typeof terms>) => {
    setMade(null);
    setTerms({...terms, ...v});
  };
  return (
    <Dialog size="L" isDismissible>
      {() => (
        <>
          <Heading slot="title">Package to license</Heading>
          <Content>
            <div className="fu-dslist">
              <span className="fu-muted">A zip with the examples, tasks held out to test a model on, what was checked, and your terms. It’s kept on this computer: you give it to whoever you agree with.</span>
              <ErrorNote error={error} />
              {!look && !error && <Loading />}
              {look && (
                <>
                  <span role="status">{`${plural(look.rows, 'example')}, ${plural(look.tasks, 'task')} held out${look.left_out ? `, ${plural(look.left_out, 'example')} left out` : ''}.`}</span>
                  {look.stops.map(s => <div key={s.what} className="fu-section" data-attn="medium">{s.say}</div>)}
                  {!!look.people.length && (
                    <fieldset className="fu-gympeople">
                      <legend>People in it</legend>
                      {look.people.map(p => {
                        let c = consent[p.name];
                        return (
                          <div key={p.name} className="fu-dsbar">
                            <Checkbox isSelected={!!c?.yes} onChange={yes => say(p.name, {yes})}>{`${p.name} said yes (${plural(p.rows, 'example')})`}</Checkbox>
                            {c?.yes && <TextField label="How they said it" aria-label={`How ${p.name} said it`} value={c.how} onChange={how => say(p.name, {how})} description="Such as: by email, 3 March" />}
                          </div>
                        );
                      })}
                      <Checkbox isSelected={leave} onChange={v => {
                        setMade(null);
                        setLeave(v);
                      }}>Leave out the examples of anyone who hasn’t</Checkbox>
                    </fieldset>
                  )}
                  {asked.details && <Checkbox isSelected={details} onChange={setDetails}>I looked at the details found, and they may stay</Checkbox>}
                  {asked.rights && <Checkbox isSelected={rights} onChange={setRights}>I may pass on what others wrote in it</Checkbox>}
                  <TextField label="Who it’s for" value={terms.to} onChange={to => term({to})} description="Leave empty for anyone you give it to" />
                  <Picker label="They may use it" value={terms.use_for} onChange={k => term({use_for: String(k)})}>
                    <PickerItem id="both">To train and to test models</PickerItem>
                    <PickerItem id="train">Only to train models</PickerItem>
                    <PickerItem id="test">Only to test models</PickerItem>
                  </Picker>
                  <Checkbox isSelected={terms.pass_on} onChange={pass_on => term({pass_on})}>They may pass it on</Checkbox>
                  <Checkbox isSelected={terms.credit} onChange={credit => term({credit})}>They have to say they used it</Checkbox>
                  <TextField label="Until" value={terms.until} onChange={until => term({until})} description="A date, or empty for no end" />
                  <TextField label="Anything else" value={terms.more} onChange={more => term({more})} description="A price, or how to reach you" />
                </>
              )}
              {made && <span role="status">{`${made.name} is ready, ${size(made.size)}. `}<a href={`/api/share/packages/${encodeURIComponent(made.name)}`} download={made.name}>Save it</a>. It’s also under Library › Share.</span>}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" slot="close">Close</Button>
            <Button variant="accent" isPending={busy} isDisabled={!look || !!look.stops.length} onPress={async () => {
              setBusy(true);
              setError('');
              try {
                setMade(await post<Made>(at, {...JSON.parse(answers), terms}));
              } catch (e: any) {
                setError(e.message);
              } finally {
                setBusy(false);
              }
            }}>Make the package</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
