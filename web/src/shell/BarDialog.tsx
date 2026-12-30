// Change the bar: the buttons down the left in the order you want them (dragged by the handle, or up and down with the
// arrows), the ones you never use taken off, and any page of Fusion put there. It changes as you go, on this device.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {Button as Press, GridList, GridListItem, useDragAndDrop} from 'react-aria-components';
import {arranged, changeBar, MOVABLE, nameOf, resetBar, setBar, showMarks, useBar, useChangingBar, useShowsMarks} from './bar';
import {Line} from './icons';
import {findFeatures} from './places';

function List() {
  let items = useBar();
  let keys = items.map(i => i.key);
  let marks = useShowsMarks();
  let [q, setQ] = useState('');
  let [said, setSaid] = useState('');
  let move = (key: string, to: number) => {
    let next = keys.filter(k => k !== key);
    next.splice(to, 0, key);
    setBar(next);
    setSaid(`${items.find(i => i.key === key)?.label}: ${to + 1} of ${keys.length}`);
  };
  let {dragAndDropHooks} = useDragAndDrop({
    getItems: picked => [...picked].map(k => ({'text/plain': String(k)})),
    onReorder: e => {
      let picked = [...e.keys].map(String);
      let next = keys.filter(k => !picked.includes(k));
      next.splice(next.indexOf(String(e.target.key)) + (e.target.dropPosition === 'after' ? 1 : 0), 0, ...picked);
      setBar(next);
    }
  });
  let off = MOVABLE.filter(p => !keys.includes(p.id));
  let places = new Set(MOVABLE.map(p => p.href));
  let found = q.trim() ? findFeatures(q).filter(f => !keys.includes(f.href) && !places.has(f.href) && f.place.id !== 'settings').slice(0, 6) : [];
  return (
    <div className="fu-barlist">
      <p>Home, All, the assistant and Settings always stay. Whatever you take off is still in All and in search.</p>
      <GridList aria-label="On the bar" items={items} dragAndDropHooks={dragAndDropHooks} selectionMode="none">
        {items.map((i, n) => (
          <GridListItem key={i.key} id={i.key} textValue={i.label} className="fu-baritem">
            <Press slot="drag" className="fu-iconbtn" aria-label={`Drag ${i.label}`}><Line name="grip" size={20} /></Press>
            <Line name={i.icon} size={22} />
            <span>{i.label}</span>
            <Press className="fu-iconbtn" aria-label={`Move ${i.label} up`} isDisabled={!n} onPress={() => move(i.key, n - 1)}><Line name="up" size={20} /></Press>
            <Press className="fu-iconbtn" aria-label={`Move ${i.label} down`} isDisabled={n === items.length - 1} onPress={() => move(i.key, n + 1)}><Line name="down" size={20} /></Press>
            <Press className="fu-iconbtn" aria-label={`Take ${i.label} off the bar`} onPress={() => setBar(keys.filter(k => k !== i.key))}><Line name="close" size={20} /></Press>
          </GridListItem>
        ))}
      </GridList>
      <span role="status" className="fu-sr-only">{said}</span>
      {off.length > 0 && (
        <section aria-label="Taken off">
          <h3>Taken off</h3>
          <ul>
            {off.map(p => (
              <li key={p.id} className="fu-baritem">
                <Line name={p.icon} size={22} /><span>{p.label}</span>
                <Press className="fu-iconbtn" aria-label={`Put ${p.label} back`} onPress={() => setBar(arranged({order: keys, off: off.filter(x => x !== p).map(x => x.id)}).map(i => i.key))}><Line name="add" size={20} /></Press>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section aria-label="Marks on the buttons">
        <h3>Marks on the buttons</h3>
        <Switch isSelected={marks} onChange={showMarks}>Show what’s waiting and where agents are at work</Switch>
        <ul className="fu-marklegend">
          <li><span className="fu-railcount" data-n="3" aria-hidden />Red: it waits for you</li>
          <li><span className="fu-railcount" data-for="agent" data-n="2" aria-hidden />Violet: it waits for an agent</li>
          <li><span className="fu-railwork" aria-hidden />Green: an agent is at work there</li>
        </ul>
      </section>
      <section aria-label="Add a page">
        <h3>Add a page</h3>
        <SearchField aria-label="Find a page to add" placeholder="Such as Chats, Files or Birthdays" value={q} onChange={setQ} />
        {q.trim() && (
          <ul>
            {found.map(f => (
              <li key={f.href} className="fu-baritem">
                <Line name={f.icon || f.place.icon} size={22} /><span>{nameOf(f)}<small>{f.place.label}</small></span>
                <Press className="fu-iconbtn" aria-label={`Add ${nameOf(f)}`} onPress={() => {
                  setBar([...keys, f.href]);
                  setQ('');
                }}><Line name="add" size={20} /></Press>
              </li>
            ))}
            {!found.length && <li>No page by that name that isn’t on the bar already.</li>}
          </ul>
        )}
      </section>
    </div>
  );
}

export function BarDialog() {
  let open = useChangingBar();
  return (
    <DialogContainer onDismiss={() => changeBar(false)}>
      {open && (
        <Dialog size="M">
          {({close}) => (
            <>
              <Heading>Change the bar</Heading>
              <Content><List /></Content>
              <ButtonGroup>
                <Button variant="secondary" onPress={resetBar}>Reset</Button>
                <Button variant="accent" onPress={close}>Done</Button>
              </ButtonGroup>
            </>
          )}
        </Dialog>
      )}
    </DialogContainer>
  );
}
