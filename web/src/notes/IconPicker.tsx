// A note's icon: one of these, or any emoji typed or pasted.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';

const ICONS: [string, string][] = [['📝', 'note'], ['📌', 'pin'], ['✅', 'done'], ['🎯', 'goal'], ['💡', 'idea'], ['⭐', 'star'], ['❤️', 'heart'], ['🔥', 'fire'],
  ['🏠', 'house'], ['👪', 'family'], ['👶', 'baby'], ['🧒', 'child'], ['🐶', 'dog'], ['🐱', 'cat'], ['🌱', 'plant'], ['🌍', 'world'],
  ['📅', 'calendar'], ['⏰', 'clock'], ['✈️', 'plane'], ['🚗', 'car'], ['🚲', 'bicycle'], ['🏖️', 'beach'], ['🗺️', 'map'], ['🎒', 'backpack'],
  ['🍳', 'cooking'], ['🥗', 'salad'], ['🍰', 'cake'], ['☕', 'coffee'], ['🛒', 'shopping'], ['💊', 'medicine'], ['🏃', 'running'], ['🧘', 'calm'],
  ['📚', 'books'], ['🎓', 'school'], ['✏️', 'pencil'], ['🔬', 'science'], ['🎵', 'music'], ['🎬', 'film'], ['🎨', 'art'], ['📷', 'camera'],
  ['💼', 'work'], ['📈', 'chart'], ['💰', 'money'], ['🧾', 'receipt'], ['🗂️', 'files'], ['🔧', 'tools'], ['💻', 'computer'], ['📞', 'phone'],
  ['🗣️', 'talking'], ['🤝', 'agreement'], ['🎁', 'present'], ['🎂', 'birthday'], ['🎄', 'tree'], ['🏆', 'cup'], ['🔒', 'lock'], ['❓', 'question']];

export function IconPicker({value, onPick}: {value: string; onPick: (icon: string) => void}) {
  let [own, setOwn] = useState('');
  return (
    <Dialog size="S">
      {({close}) => {
        let pick = (i: string) => {
          onPick(i);
          close();
        };
        return (
          <>
            <Heading slot="title">Icon</Heading>
            <Content>
              <div className="fu-noteicons" role="group" aria-label="Icons">
                {ICONS.map(([i, name]) => <button key={i} type="button" aria-label={name} title={name} aria-pressed={i === value} onClick={() => pick(i)}>{i}</button>)}
              </div>
              <form className="fu-noteown" onSubmit={e => {
                e.preventDefault();
                own.trim() && pick(own.trim());
              }}>
                <input className="fu-input" aria-label="Any other emoji" placeholder="Any other emoji" value={own} maxLength={12} onChange={e => setOwn(e.target.value)} />
                <button type="submit" className="fu-btn fu-sm" disabled={!own.trim()}>Use it</button>
              </form>
            </Content>
            <ButtonGroup>
              {value ? <Button variant="secondary" onPress={() => pick('')}>Remove the icon</Button> : null}
              <Button variant="secondary" onPress={close}>Cancel</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}
