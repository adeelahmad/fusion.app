// Appearance: light or dark, the accent colour (every button, switch, link and selection takes it), text size,
// density and the attention map. It changes as you choose and is kept in this browser.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Button} from '@react-spectrum/s2/Button';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Switch} from '@react-spectrum/s2/Switch';
import {Link} from '@react-spectrum/s2/Link';
import {TextField} from '@react-spectrum/s2/TextField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {useScreens, wearTheme} from '../plugins/PluginFrame';
import {DEFAULT_LOOK, Density, TextSize, Theme, useTheme} from '../theme';
import {keep, kept} from '../kept';
import {changeBar} from '../shell/bar';
import {buttonFill, contrast, isHex, S2_ACCENT} from '../color';

const ACCENTS: [string, string, string][] = [
  ['', 'Blue', S2_ACCENT],
  ['#5b4cf0', 'Indigo', '#5b4cf0'],
  ['#8a3fd8', 'Violet', '#8a3fd8'],
  ['#d6246e', 'Pink', '#d6246e'],
  ['#d0342c', 'Red', '#d0342c'],
  ['#c2570c', 'Orange', '#c2570c'],
  ['#1e8a4c', 'Green', '#1e8a4c'],
  ['#0f8389', 'Teal', '#0f8389'],
  ['#4b5563', 'Graphite', '#4b5563']
];

/** The themes your plugins bring (none: nothing to pick). */
function PluginThemes() {
  let {themes, theme} = useScreens();
  if (!themes.length) {
    return null;
  }
  return (
    <section>
      <h3>Theme</h3>
      <Picker aria-label="Theme" selectedKey={theme && themes.some(t => t.plugin === theme) ? theme : ''}
        onSelectionChange={k => wearTheme(k ? String(k) : null).catch(e => ToastQueue.negative(e.message))}>
        {[<PickerItem key="" id="">Fusion</PickerItem>, ...themes.map(t => <PickerItem key={t.plugin} id={t.plugin}>{t.name}</PickerItem>)]}
      </Picker>
    </section>
  );
}

/** Every choice about looks; each takes effect as it's made. */
export function Looks() {
  let {look, setLook} = useTheme();
  let preset = ACCENTS.find(a => a[0] === look.accent);
  let [custom, setCustom] = useState(preset ? '' : look.accent);
  let [home, setHome] = useState(() => kept('home') || 'search');
  let shown = look.accent || S2_ACCENT;
  let fill = buttonFill(shown);
  let ratio = contrast(fill, '#ffffff');
  let pickCustom = (v: string) => {
    setCustom(v);
    let hex = v.trim().startsWith('#') ? v.trim() : '#' + v.trim();
    if (isHex(hex) && hex.length === 7) {
      setLook({accent: hex.toLowerCase()});
    }
  };
  return (
    <div className="fu-look">
      <section>
        <h3>Colour scheme</h3>
        <SegmentedControl aria-label="Colour scheme" selectedKey={look.scheme} onSelectionChange={k => setLook({scheme: k as Theme})}>
          <SegmentedControlItem id="system">Match the system</SegmentedControlItem>
          <SegmentedControlItem id="light">Light</SegmentedControlItem>
          <SegmentedControlItem id="dark">Dark</SegmentedControlItem>
        </SegmentedControl>
      </section>
      <section>
        <h3 id="accent-label">Accent colour</h3>
        <p className="fu-muted">What you act on: buttons, switches, checkboxes, links, the selection and the focus ring.</p>
        <div className="fu-swatches" role="radiogroup" aria-labelledby="accent-label">
          {ACCENTS.map(([id, name, hex]) => (
            <button key={name} type="button" role="radio" aria-checked={look.accent === id} aria-label={name} title={name}
              className="fu-swatch" style={{background: hex}} onClick={() => {
                setCustom('');
                setLook({accent: id});
              }}>
              {look.accent === id && <svg viewBox="0 0 20 20" width="20" height="20" aria-hidden><path d="M5 10.5l3.2 3.2L15 7" fill="none" stroke="#fff" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" /></svg>}
            </button>
          ))}
          <label className="fu-swatch fu-custom" title="Your own colour" data-on={!preset || undefined}>
            <input type="color" aria-label="Your own colour" value={isHex(custom) ? custom : shown} onChange={e => pickCustom(e.target.value)} />
          </label>
        </div>
        <div className="fu-row">
          <TextField label="Or a hex colour" value={custom} onChange={pickCustom} placeholder="#1e8a4c" styles={{width: 180} as any}
            validate={v => (!v || isHex(v.startsWith('#') ? v : '#' + v) ? null : 'Six hex digits, like #1e8a4c')} />
          <div className="fu-lookpreview" aria-hidden>
            <span className="fu-btn fu-primary">Save</span>
            <span className="fu-link">A link</span>
            <span className="fu-status" data-tone="info">Selected</span>
          </div>
        </div>
        <p className={ratio >= 4.5 ? 'fu-muted' : 'fu-warnline'}>
          {fill.toLowerCase() !== shown.toLowerCase()
            ? `Buttons use a darker shade (${fill}) so white text on them reads well (${ratio.toFixed(1)}:1).`
            : `White text on it: ${ratio.toFixed(1)}:1${ratio >= 4.5 ? ', easy to read' : ''}.`}
        </p>
      </section>
      <PluginThemes />
      <section>
        <h3>Text size</h3>
        <SegmentedControl aria-label="Text size" selectedKey={look.text} onSelectionChange={k => setLook({text: k as TextSize})}>
          <SegmentedControlItem id="small">Small</SegmentedControlItem>
          <SegmentedControlItem id="default">Default</SegmentedControlItem>
          <SegmentedControlItem id="large">Large</SegmentedControlItem>
          <SegmentedControlItem id="larger">Larger</SegmentedControlItem>
          <SegmentedControlItem id="largest">Largest</SegmentedControlItem>
        </SegmentedControl>
      </section>
      <section>
        <h3>Spacing</h3>
        <SegmentedControl aria-label="Spacing" selectedKey={look.density} onSelectionChange={k => setLook({density: k as Density})}>
          <SegmentedControlItem id="comfortable">Comfortable</SegmentedControlItem>
          <SegmentedControlItem id="compact">Compact</SegmentedControlItem>
        </SegmentedControl>
      </section>
      <section>
        <h3>The bar on the left</h3>
        <ActionButton onPress={() => changeBar()}>Change the bar…</ActionButton>
        <p className="fu-muted">Put its buttons in your order, take off what you don’t use, and add any page.</p>
      </section>
      <section>
        <h3>Home shows</h3>
        <SegmentedControl aria-label="Home shows" selectedKey={home} onSelectionChange={k => {
          setHome(String(k));
          keep('home', String(k));
        }}>
          <SegmentedControlItem id="search">The search box</SegmentedControlItem>
          <SegmentedControlItem id="dashboard">The Dashboard</SegmentedControlItem>
        </SegmentedControl>
      </section>
      <section>
        <Switch isSelected={look.map} onChange={map => setLook({map})}>Show the attention map</Switch>
        <p className="fu-muted">Outlines what each part of a page asks of you: the one main thing (solid), what supports it (dashed), the rest (dotted).</p>
      </section>
    </div>
  );
}

export function AppearanceDialog() {
  let {setLook} = useTheme();
  let [n, setN] = useState(0);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading>Appearance</Heading>
          <Content><Looks key={n} /></Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={() => {
              setLook(DEFAULT_LOOK);
              setN(n + 1);
            }}>Reset</Button>
            <Button variant="accent" onPress={close}>Done</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** The attention map's key, while the map is on. */
export function AttentionLegend() {
  let {setLook} = useTheme();
  return (
    <aside className="fu-maplegend" aria-label="Attention map">
      <b>Attention map</b>
      <span><i style={{outline: '3px solid var(--fu-accent)'}} />High: the one main thing</span>
      <span><i style={{outline: '2px dashed light-dark(#292929, #D0D0D0)'}} />Medium: supports it</span>
      <span><i style={{outline: '1px dotted var(--fu-ink-3)'}} />Low: the rest</span>
      <Link onPress={() => setLook({map: false})}>Hide the map</Link>
    </aside>
  );
}
