// Settings: every setting Fusion has, in the sections config.yml groups them in, each described by the server
// (label, help, type, choices, limits, where it's set and what Fusion made of it). Find one, change it, save;
// the API key goes to the secrets file. Your fields at the end.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Badge} from '@react-spectrum/s2/Badge';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox, CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {LinkButton} from '@react-spectrum/s2/LinkButton';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {FieldSettings} from '../fields/fields';
import {StopWords} from '../components/StopWords';
import {AskSettings} from '../components/AskSettings';
import {SEARCH_ID, SearchSettings} from '../components/SearchSettings';
import {McpSettings} from '../components/McpSettings';
import {MattermostSettings} from '../components/MattermostSettings';
import {TelegramSettings} from '../components/TelegramSettings';
import {EASE_ID, EaseCard} from '../components/Ease';
import {MEMORY_ID, MemoryCard} from '../components/MemorySettings';
import {VOICE_ID, VoiceSettingsCard} from '../voice/VoiceSettings';
import {SPEND_ID, SpendCard} from '../components/SpendSettings';
import {COSTS_ID, CostsCard} from '../components/CostsSettings';
import {PRIVACY_ID, PrivacyCard} from '../components/UsageStats';
import {ASSISTANT_ID, AssistantCard} from '../assistant/AssistantSettings';
import {CaptureSettings} from '../components/CaptureSettings';
import {CheapModelSettings} from '../components/CheapModelSettings';
import {MailSettings} from '../components/MailSettings';
import {MeshSettings} from '../components/MeshSettings';
import {PhoneSettings} from '../components/PhoneSettings';
import {SyncSettings} from '../components/SyncSettings';
import {DbpediaNodeSettings} from '../components/DbpediaNodeSettings';
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import {get, post, put, useApi} from '../api';
import {useInfo} from '../App';
import {ErrorNote, Loading, Page, PageHeader} from '../components/Page';
import {navigate} from '../router';
import {Looks} from '../components/Appearance';
import {TOPICS} from '../settings/topics';
import {ClassBadge} from '../components/ClassBadge';

interface Setting {
  key: string;
  label: string;
  group: string;
  help: string;
  type: 'bool' | 'int' | 'float' | 'text' | 'list' | 'items';
  default: any;
  choices?: any[];
  suggest?: string[];
  min?: number | null;
  max?: number | null;
  step?: number | null;
  restart?: boolean;
  secret?: boolean;
  plain?: boolean;
  hidden?: boolean;
}
interface SettingsData {
  settings: Record<string, any>;
  now: Record<string, any>;
  source: Record<string, string>;
  schema: Setting[];
  groups: string[];
  providers: string[];
  config_file: string;
  secrets_file: string;
}
interface Tool {name: string; step: string; command: string}
interface PeerRemote {node: string; remote: string}

const OUTPUTS: [string, string][] = [['txt', 'Text'], ['srt', 'Subtitles (SRT)'], ['dialog', 'Dialogue'], ['json', 'JSON']];
const IGNORE_PRESETS: [string, string][] = [['system', 'System files (.DS_Store, Thumbs.db, ._*)'], ['nas', 'NAS and snapshot folders (@eaDir, #recycle)'],
  ['partial', 'Files still arriving (*.part, *.crdownload)'], ['sync', "Sync and backup tools' folders (.git, .stfolder)"]];
const REPAIR_STEPS = ['restore', 'denoise', 'dehum', 'declip', 'declick', 'dereverb', 'isolate', 'upscale', 'level', 'slow'];
const LINKS: Record<string, [string, string]> = {
  'Storage': ['/storage', 'Open Storage'],
  'Nodes': ['/nodes', 'Open Nodes'],
  'Watched folders': ['/watch', 'Open Watched folders']
};
const FIELDS_ID = 'your-fields';
const ASK_ID = 'ask-settings';
const MCP_ID = 'mcp-settings';
const MATTERMOST_ID = 'mattermost-settings';
const TELEGRAM_ID = 'telegram-settings';
const CAPTURE_ID = 'capture-settings';
const MAIL_ID = 'mail-settings';
const MESH_ID = 'mesh-settings';
const PHONES_ID = 'phone-settings';
const SYNC_ID = 'sync-settings';

const same = (a: any, b: any) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
const OWN_PANEL = new Set(['stopwords_add', 'stopwords_keep', 'stopwords_use', 'wordcloud_stopwords']);  // edited in their own panel
// the model picked for you per provider when none is set (Set up AI): a capable, not dear one; change it as you like
const AI_MODELS: Record<string, string> = {
  openai: 'gpt-5-mini',
  anthropic: 'claude-sonnet-5-5',
  openrouter: 'openai/gpt-5-mini',
  ollama: 'qwen3:8b'
};
// (rust/ml's gemma4::MODEL)
const GEMMA = 'gemma-4-e2b-it';
const anchor = (group: string) => 'settings-' + group.toLowerCase().replace(/[^a-z0-9]+/g, '-');

function show(v: any): string {
  if (Array.isArray(v)) {
    return v.length ? v.map(x => (typeof x === 'object' ? JSON.stringify(x) : String(x))).join(', ') : 'none';
  }
  if (typeof v === 'boolean') {
    return v ? 'on' : 'off';
  }
  if (v === '' || v == null) {
    return 'empty';
  }
  return typeof v === 'object' ? JSON.stringify(v) : String(v);
}

function sourceNote(src: string | undefined, configFile: string): string {
  if (!src) {
    return '';
  }
  if (src.startsWith('env:')) {
    return `set by ${src.slice(4)} in the environment, which wins over ${configFile.split('/').pop()}`;
  }
  if (src.startsWith('file:')) {
    return `set in ${src.slice(5)}, which wins over ${configFile.split('/').pop()}`;
  }
  return src === 'secrets' ? 'kept in the secrets file' : '';
}

/** Every setting on one page, or with a topic (settings/topics.ts) only that topic's. */
export default function SettingsPage({topic: at}: {topic?: string}) {
  let topic = TOPICS.find(t => t.id === at);
  let card = (id: string) => !topic || topic.cards.includes(id);
  let res = useApi<SettingsData>('/api/settings');
  let {refresh} = useInfo();
  let [s, setS] = useState<Record<string, any>>({});
  let [key, setKey] = useState('');
  let [q, setQ] = useState(() => new URLSearchParams(window.location.search).get('q') || '');  // ?q=ffmpeg: that setting
  let [onlyChanged, setOnlyChanged] = useState(false);
  let [busy, setBusy] = useState('');
  let [test, setTest] = useState<{ok: boolean; text: string} | null>(null);
  // /settings?section=ai (the Set up AI buttons): straight to AI, a model already picked for the provider, the key
  // field focused, so it's paste and Save
  let [setUp] = useState(() => {
    let p = new URLSearchParams(window.location.search);
    return p.get('section') === 'ai' || window.location.hash === '#ai';
  });
  useEffect(() => {
    if (res.data) {
      let now = res.data.settings;
      let model = AI_MODELS[String(now.ai_provider || '')];
      setS(setUp && !now.ai_model && model ? {...now, ai_model: model} : now);
    }
  }, [res.data, setUp]);
  let loaded = !!res.data;
  useEffect(() => {
    if (!loaded || !setUp) {
      return;
    }
    let el = document.getElementById(anchor('AI'));
    if (el) {
      window.scrollTo({top: window.scrollY + el.getBoundingClientRect().top - 80});
      let field = document.getElementById(res.data?.settings.ai_api_key || res.data?.settings.ai_provider === 'fusion' ? 'setting-ai_provider' : 'setting-ai_api_key');
      field?.focus();
    }
  }, [loaded, setUp]);  // eslint-disable-line react-hooks/exhaustive-deps
  // /settings#search-answers: a link to one of the parts below
  useEffect(() => {
    let id = window.location.hash.slice(1);
    if (loaded && id && id !== 'ai') {
      requestAnimationFrame(() => document.getElementById(id)?.scrollIntoView());
    }
  }, [loaded]);
  let data = res.data;
  if (!data) {
    return res.error ? <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page> : <Loading />;
  }
  let orig = data.settings;
  let changed = Object.keys(s).filter(k => k in orig && k !== 'ai_api_key' && k !== 'ai_key_from_env' && !same(s[k], orig[k]));
  let dirty = changed.length > 0 || key.trim() !== '';
  let set = (k: string) => (v: any) => setS(x => {
    // a new provider: its usual model too, unless a model of your own is typed
    if (k === 'ai_provider' && (!x.ai_model || Object.values(AI_MODELS).includes(x.ai_model))) {
      return {...x, ai_provider: v, ai_model: AI_MODELS[String(v)] ?? x.ai_model};
    }
    return {...x, [k]: v};
  });
  let labelOf = (k: string) => data!.schema.find(x => x.key === k)?.label || k;

  let save = async () => {
    setBusy('save');
    try {
      let r = changed.length ? await post('/api/settings', Object.fromEntries(changed.map(k => [k, s[k]]))) : {restart: []};
      if (key.trim()) {
        await post('/api/settings/secret', {ai_api_key: key.trim()});
        setKey('');
      }
      let later = (r.restart || []).map(labelOf);
      if (later.length) {
        ToastQueue.info(`Saved. ${later.join(', ')}: restart Fusion for ${later.length > 1 ? 'these' : 'this'} to apply.`, {timeout: 8000});
      } else {
        ToastQueue.positive('Settings saved', {timeout: 3000});
      }
      res.reload();
      refresh();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  let runTest = async () => {
    setBusy('test');
    setTest(null);
    try {
      if (dirty) {
        await save();
      }
      let r = await post('/api/ai/test');
      setTest({ok: true, text: `${r.model} answered in ${r.seconds}s: “${r.reply}”`});
    } catch (e: any) {
      setTest({ok: false, text: e.message});
    } finally {
      setBusy('');
    }
  };

  let words = q.toLowerCase().split(/\s+/).filter(Boolean);
  let visible = data.schema.filter(st => {
    if (OWN_PANEL.has(st.key)) {
      return false;
    }
    let value = st.secret ? orig[st.key] : s[st.key];
    if (st.hidden && same(value, st.default)) {
      return false;
    }
    if (onlyChanged && (st.secret ? !orig.ai_api_key : same(value, st.default))) {
      return false;
    }
    let hay = `${st.label} ${st.key} ${st.help} ${st.group}`.toLowerCase();
    return words.every(w => hay.includes(w));
  });
  let groups = data.groups.filter(g => (!topic || topic.groups.includes(g)) && visible.some(st => st.group === g));
  let showFields = card(FIELDS_ID) && !onlyChanged && (!words.length || words.every(w => 'fields your fields custom metadata links kinds of link two-way reverse'.includes(w)));
  let showSearch = card(SEARCH_ID) && !onlyChanged && (!words.length || words.every(w => 'search answers ai answer web results searxng google model questions password'.includes(w)));
  let showAsk = card(ASK_ID) && !onlyChanged && (!words.length || words.every(w => 'ask sources folders files web search searxng brave duckduckgo models fallback endpoints research'.includes(w)));
  let showMcp = card(MCP_ID) && !onlyChanged && (!words.length || words.every(w => 'mcp remote access tunnel cloudflare token quick named domain hostname claude assistant'.includes(w)));
  let showMattermost = card(MATTERMOST_ID) && !onlyChanged && (!words.length || words.every(w => 'mattermost chat channels bot server team messages read token questions slack'.includes(w)));
  let showTelegram = card(TELEGRAM_ID) && !onlyChanged && (!words.length || words.every(w => 'telegram bot botfather alerts phone chat token link failed files questions'.includes(w)));
  let showCapture = card(CAPTURE_ID) && !onlyChanged && (!words.length || words.every(w => 'screen capture record recording meeting video microphone pause exclude apps private keep'.includes(w)));
  let showMesh = card(MESH_ID) && !onlyChanged && (!words.length || words.every(w => 'mesh nebula vpn network phone laptop devices remote access certificate qr lighthouse revoke'.includes(w)));
  let showPhones = card(PHONES_ID) && !onlyChanged && (!words.length || words.every(w => 'iphone ipad ios phone app keyboard pair qr clipboard dictionary archive search'.includes(w)));
  let showSync = card(SYNC_ID) && !onlyChanged && (!words.length || words.every(w => 'sync between devices icloud drive folder clipboard dictionary search index passphrase mac computers'.includes(w)));
  let showMail = card(MAIL_ID) && !onlyChanged && (!words.length || words.every(w => 'email mail imap inbox account gmail outlook icloud attachments sender password'.includes(w)));
  let showVoice = card(VOICE_ID) && !onlyChanged && (!words.length || words.every(w => 'voice speak speech talk microphone mic hands-free push to talk say read aloud answers pace my own copy punjabi urdu'.includes(w)));
  let jump = (id: string) => {  // the page scrolls: the section's top just under the header
    let el = document.getElementById(id);
    if (el) {
      window.scrollTo({top: window.scrollY + el.getBoundingClientRect().top - 80, behavior: 'smooth'});
    }
  };

  return (
    <Page>
      <PageHeader
        title={topic?.label || 'All settings'}
        description={topic ? topic.about : <span className={style({overflowWrap: 'anywhere'})}>Saved to <code>{data.config_file}</code>, the API key to <code>{data.secrets_file}</code>. Command-line flags and PYTTS_ environment variables win over the file.</span>}
        actions={topic ? groups.length ? <Button variant="accent" onPress={save} isPending={busy === 'save'} isDisabled={!dirty}>Save</Button> : undefined : <>
          <SearchField aria-label="Find a setting" placeholder="Find a setting" value={q} onChange={setQ} styles={style({width: 224})} />
          <Switch isSelected={onlyChanged} onChange={setOnlyChanged}>Changed only</Switch>
          <Button variant="accent" onPress={save} isPending={busy === 'save'} isDisabled={!dirty}>Save</Button>
        </>} />
      <div className={topic ? style({display: 'grid', gridTemplateColumns: ['minmax(0, 1fr)']}) : style({display: 'grid', gridTemplateColumns: {default: ['minmax(0, 1fr)'], lg: ['192px', 'minmax(0, 1fr)']}, columnGap: 40, alignItems: 'start'})}>
        {!topic && <nav aria-label="Settings on this page" className={style({display: {default: 'none', lg: 'flex'}, flexDirection: 'column', gap: 2, position: 'sticky', top: 80})}>
          {groups.map(g => {
            let n = visible.filter(st => st.group === g && st.key in orig && !same(s[st.key], orig[st.key])).length;
            return (
              <button key={g} type="button" onClick={() => jump(anchor(g))} className={navItem}>
                <span>{g}</span>
                {n > 0 && <span className={style({font: 'detail-sm', color: 'accent'})} aria-label={`${n} not saved`}>{n}</span>}
              </button>
            );
          })}
          {showFields && <button type="button" onClick={() => jump(FIELDS_ID)} className={navItem}><span>Fields</span></button>}
          <button type="button" onClick={() => jump(ASSISTANT_ID)} className={navItem}><span>Assistant</span></button>
          <button type="button" onClick={() => jump(COSTS_ID)} className={navItem}><span>Costs</span></button>
          <button type="button" onClick={() => jump(SPEND_ID)} className={navItem}><span>AI spend</span></button>
          <button type="button" onClick={() => jump(MEMORY_ID)} className={navItem}><span>Memory</span></button>
          <button type="button" onClick={() => jump(EASE_ID)} className={navItem}><span>When this computer is busy</span></button>
          {showVoice && <button type="button" onClick={() => jump(VOICE_ID)} className={navItem}><span>Voice</span></button>}
          <button type="button" onClick={() => jump(PRIVACY_ID)} className={navItem}><span>Privacy</span></button>
          <button type="button" onClick={() => navigate('/settings/music')} className={navItem}><span>Music</span></button>
          <button type="button" onClick={() => navigate('/settings/notifications')} className={navItem}><span>Notifications</span></button>
          <button type="button" onClick={() => navigate('/settings/plugins')} className={navItem}><span>Plugins</span></button>
          <button type="button" onClick={() => navigate('/system/backups')} className={navItem}><span>Backups</span></button>
          {showSearch && <button type="button" onClick={() => jump(SEARCH_ID)} className={navItem}><span>Search answers and the web</span></button>}
          {showAsk && <button type="button" onClick={() => jump(ASK_ID)} className={navItem}><span>Chats</span></button>}
          {showMcp && <button type="button" onClick={() => jump(MCP_ID)} className={navItem}><span>MCP and remote access</span></button>}
          {showMattermost && <button type="button" onClick={() => jump(MATTERMOST_ID)} className={navItem}><span>Mattermost</span></button>}
          {showTelegram && <button type="button" onClick={() => jump(TELEGRAM_ID)} className={navItem}><span>Telegram</span></button>}
          {showCapture && <button type="button" onClick={() => jump(CAPTURE_ID)} className={navItem}><span>Screen capture</span></button>}
          {showMail && <button type="button" onClick={() => jump(MAIL_ID)} className={navItem}><span>Email accounts</span></button>}
          {showMesh && <button type="button" onClick={() => jump(MESH_ID)} className={navItem}><span>Mesh</span></button>}
          {showPhones && <button type="button" onClick={() => jump(PHONES_ID)} className={navItem}><span>iPhone and iPad</span></button>}
          {showSync && <button type="button" onClick={() => jump(SYNC_ID)} className={navItem}><span>Sync between devices</span></button>}
        </nav>}
        <div className={style({display: 'flex', flexDirection: 'column', gap: 24, minWidth: 0})}>
          {card('looks') && topic && <section className="fu-section" data-attn="medium" aria-label="Looks"><Looks /></section>}
          {card('music') && !onlyChanged && !words.length && <MusicCard />}
          {card('secrets') && !onlyChanged && !words.length && <SecretsCard />}
          {card('store') && !onlyChanged && !words.length && <SettingsStoreCard />}
          {card(ASSISTANT_ID) && !onlyChanged && (!words.length || words.every(w => 'assistant agent permission mode autopilot ask allow everything tools'.includes(w))) && <AssistantCard />}
          {card(COSTS_ID) && !onlyChanged && (!words.length || words.every(w => 'costs grant ok approve machines training aws budget usd price'.includes(w))) && <CostsCard />}
          {card(SPEND_ID) && !onlyChanged && (!words.length || words.every(w => 'ai spend budget cost price tokens paid free month usd'.includes(w))) && <SpendCard />}
          {card(MEMORY_ID) && !onlyChanged && (!words.length || 'memory'.includes(q.trim().toLowerCase())) && <MemoryCard />}
          {card(EASE_ID) && !onlyChanged && (!words.length || words.every(w => 'busy computer slow down pause wait load processor battery hot heat automatic automatically'.includes(w))) && <EaseCard />}
          {showVoice && <VoiceSettingsCard />}
          {card(PRIVACY_ID) && !onlyChanged && (!words.length || words.every(w => 'privacy usage statistics analytics telemetry anonymous tracking'.includes(w))) && <PrivacyCard />}
          {!groups.length && !topic && (
            <span className={style({font: 'body', color: 'neutral-subdued'})}>
              {onlyChanged && !words.length ? 'Everything is as it comes: no setting is changed from its default.' : `No setting matches “${q}”.`}
            </span>
          )}
          {groups.map(g => (
            <section key={g} id={anchor(g)} className="fu-section" data-attn="medium" style={{gap: 0, scrollMarginTop: 80}}>
              <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap', paddingBottom: 4})}>
                <h2 className={style({font: 'heading', margin: 0})}>{g}</h2>
                <div className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
                  {g === 'AI' && <Button variant="secondary" size="S" isPending={busy === 'test'} onPress={runTest}>Test it</Button>}
                  {LINKS[g] && <LinkButton variant="secondary" size="S" href={LINKS[g][0]}>{LINKS[g][1]}</LinkButton>}
                </div>
              </div>
              {g === 'AI' && test && (
                <InlineAlert variant={test.ok ? 'positive' : 'negative'} styles={style({marginY: 8})}>
                  <Heading>{test.ok ? 'It works' : 'It doesn’t work yet'}</Heading>
                  <Content>{test.text}</Content>
                </InlineAlert>
              )}
              {g === 'AI' && s.ai_provider === 'fusion' && (
                <p className={style({font: 'body-sm', color: 'neutral-subdued', marginY: 4})}>
                  AI is free here: Fusion’s own model runs on this computer, with no account and no key. If your computer can run a
                  larger model, Ollama and LM Studio are free too. A paid provider is optional.
                  {' '}{s.ai_model === GEMMA
                    ? 'Gemma 4 is picked: it also reads the pictures and sounds you give it. It downloads once (3.4 GB) and needs about 5 GB of free memory.'
                    : 'Gemma 4, by Google, writes better and also reads pictures and sounds. It downloads once (3.4 GB) and needs about 5 GB of free memory.'}
                  {' '}<ActionButton size="S" onPress={() => set('ai_model')(s.ai_model === GEMMA ? '' : GEMMA)}>
                    {s.ai_model === GEMMA ? 'Go back to the small model' : 'Use Gemma 4'}
                  </ActionButton>
                </p>
              )}
              {g === 'Search' && <StopWords />}
              {visible.filter(st => st.group === g).map(st => (
                <SettingRow key={st.key} st={st} value={s[st.key]} saved={orig[st.key]} onChange={set(st.key)}
                  now={data!.now[st.key]} source={data!.source[st.key]} configFile={data!.config_file}
                  apiKey={key} onApiKey={setKey} keySaved={!!orig.ai_api_key} keyFromEnv={!!orig.ai_key_from_env} />
              ))}
              {g === 'Knowledge graph' && <DbpediaNodeSettings />}
              {g === 'AI' && <CheapModelSettings />}
            </section>
          ))}
          {showFields && <YourFields />}
          {showSearch && <SearchSettings />}
          {showAsk && <AskSection />}
          {showMcp && <McpSection />}
          {showMattermost && <MattermostSection />}
          {showTelegram && <TelegramSection />}
          {showCapture && <CaptureSection />}
          {showMail && <MailSection />}
          {showMesh && <MeshSection />}
          {showPhones && <PhonesSection />}
          {showSync && <SyncSection />}
          {dirty && (
            <div role="status" className={style({position: 'sticky', bottom: 16, display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap',
              padding: 12, paddingStart: 16, borderRadius: 'lg', backgroundColor: 'elevated', boxShadow: 'elevated', zIndex: 2})}>
              <span className={style({font: 'body-sm'})}>
                {changed.length + (key.trim() ? 1 : 0)} change{changed.length + (key.trim() ? 1 : 0) === 1 ? '' : 's'} not saved: {[...changed.map(labelOf), ...(key.trim() ? ['API key'] : [])].join(', ')}
              </span>
              <div className={style({display: 'flex', gap: 8})}>
                <Button variant="secondary" size="S" onPress={() => {
                  setS(orig);
                  setKey('');
                }}>Discard</Button>
                <Button variant="accent" size="S" onPress={save} isPending={busy === 'save'}>Save</Button>
              </div>
            </div>
          )}
        </div>
      </div>
    </Page>
  );
}

const navItem = style({
  display: 'flex',
  justifyContent: 'space-between',
  alignItems: 'center',
  gap: 8,
  paddingX: 8,
  paddingY: 4,
  borderRadius: 'default',
  borderWidth: 0,
  backgroundColor: {default: 'transparent', ':hover': 'gray-100'},
  color: {default: 'neutral-subdued', ':hover': 'neutral'},
  font: 'body-sm',
  textAlign: 'start',
  cursor: 'pointer',
  outlineStyle: {default: 'none', ':focus-visible': 'solid'},
  outlineColor: 'focus-ring',
  outlineWidth: 2
});

const rowStyle = style({
  display: 'grid',
  gridTemplateColumns: {default: ['minmax(0, 1fr)'], md: ['minmax(0, 1fr)', 'minmax(224px, 336px)']},
  columnGap: 24,
  rowGap: 8,
  alignItems: 'start',
  paddingY: 16,
  borderWidth: 0,
  borderBottomWidth: 1,
  borderStyle: 'solid',
  borderColor: 'gray-100'
});

const wideRowStyle = style({
  display: 'flex',
  flexDirection: 'column',
  gap: 8,
  paddingY: 16,
  borderWidth: 0,
  borderBottomWidth: 1,
  borderStyle: 'solid',
  borderColor: 'gray-100'
});

function SettingRow({st, value, saved, onChange, now, source, configFile, apiKey, onApiKey, keySaved, keyFromEnv}: {
  st: Setting; value: any; saved: any; onChange: (v: any) => void; now: any; source?: string; configFile: string;
  apiKey: string; onApiKey: (v: string) => void; keySaved: boolean; keyFromEnv: boolean;
}) {
  let locked = !!source && (source.startsWith('env:') || source.startsWith('file:'));
  let unsaved = st.secret ? apiKey.trim() !== '' : !same(value, saved);
  let notDefault = !st.secret && !same(value, st.default);
  let id = `setting-${st.key}`;
  let note = sourceNote(source, configFile);
  let meta = [
    !st.secret && notDefault ? `default ${show(st.default)}` : '',
    now !== undefined && !unsaved ? `Fusion uses ${show(now)}` : '',
    note,
    st.restart ? 'applies when Fusion restarts' : ''
  ].filter(Boolean);
  return (
    <div className={st.type === 'items' ? wideRowStyle : rowStyle}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0})}>
        <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap'})}>
          <label htmlFor={id} id={`${id}-label`} className={style({font: 'ui', fontWeight: 'bold'})}>{st.label}</label>
          {unsaved && <Badge variant="notice" size="S">not saved</Badge>}
          {!unsaved && notDefault && !locked && (
            <ActionButton size="XS" isQuiet onPress={() => onChange(st.default)} aria-label={`Reset ${st.label} to its default`}>
              <Text>Reset</Text>
            </ActionButton>
          )}
        </div>
        {st.help && <span className={style({font: 'body-sm', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{st.help}</span>}
        <span className={style({font: 'detail-sm', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>
          <code className={style({font: 'code-xs'})}>{st.key}</code>{meta.length ? ' · ' + meta.join(' · ') : ''}
        </span>
      </div>
      <div className={style({minWidth: 0})}>
        <Control st={st} value={value} onChange={onChange} id={id} isDisabled={locked}
          apiKey={apiKey} onApiKey={onApiKey} keySaved={keySaved} keyFromEnv={keyFromEnv} />
      </div>
    </div>
  );
}

function Control({st, value, onChange, id, isDisabled, apiKey, onApiKey, keySaved, keyFromEnv}: {
  st: Setting; value: any; onChange: (v: any) => void; id: string; isDisabled: boolean;
  apiKey: string; onApiKey: (v: string) => void; keySaved: boolean; keyFromEnv: boolean;
}) {
  let labelled = {'aria-labelledby': `${id}-label`, id};
  let full = style({width: 'full'});
  if (st.secret) {
    return (
      <TextField {...labelled} type="password" value={apiKey} onChange={onApiKey} styles={full}
        placeholder={keyFromEnv ? 'from the environment' : keySaved ? 'saved: type a new one to replace it' : 'not needed for Ollama or LM Studio'} />
    );
  }
  if (st.key === 'ai_model') {
    return <ModelField value={value} onChange={onChange} labelled={labelled} isDisabled={isDisabled} />;
  }
  if (st.key === 'outputs') {
    let v: string[] = Array.isArray(value) ? value : [];
    return (
      <CheckboxGroup aria-labelledby={`${id}-label`} value={Array.from(new Set(['txt', ...v]))} isDisabled={isDisabled}
        onChange={next => onChange(['txt', ...next.filter(x => x !== 'txt')])}>
        {OUTPUTS.map(([k, l]) => <Checkbox key={k} value={k} isDisabled={k === 'txt'}>{l}</Checkbox>)}
      </CheckboxGroup>
    );
  }
  if (st.key === 'watch_ignore_presets') {
    return (
      <CheckboxGroup aria-labelledby={`${id}-label`} value={Array.isArray(value) ? value : []} isDisabled={isDisabled} onChange={onChange}>
        {IGNORE_PRESETS.map(([k, l]) => <Checkbox key={k} value={k}>{l}</Checkbox>)}
      </CheckboxGroup>
    );
  }
  if (st.key === 'peer_remotes') {
    return <PeerRemotesEditor value={Array.isArray(value) ? value : []} onChange={onChange} isDisabled={isDisabled} />;
  }
  if (st.type === 'items') {
    return <ToolsEditor value={Array.isArray(value) ? value : []} onChange={onChange} isDisabled={isDisabled} />;
  }
  if (st.type === 'bool') {
    return <Switch {...labelled} isSelected={!!value} onChange={onChange} isDisabled={isDisabled}>{value ? 'On' : 'Off'}</Switch>;
  }
  if (st.choices?.length) {
    let numeric = typeof st.choices[0] === 'number';
    // Fusion's own model (a small one it runs itself): what AI uses when nothing else is set up
    let choices = st.key === 'ai_provider' && !st.choices.includes('fusion') ? ['fusion', ...st.choices] : st.choices;
    let shown = (c: any) => st.key === 'ai_provider' && c === 'fusion' ? 'fusion (Fusion’s own model: free, on this computer)' : String(c);
    return (
      <Picker {...labelled} value={value == null ? null : String(value)} isDisabled={isDisabled} styles={full}
        onChange={k => onChange(numeric ? Number(k) : String(k))}>
        {choices.map(c => <PickerItem key={String(c)} id={String(c)}>{shown(c)}</PickerItem>)}
      </Picker>
    );
  }
  if (st.type === 'int' || st.type === 'float') {
    return (
      <NumberField {...labelled} value={typeof value === 'number' ? value : Number(value) || 0} isDisabled={isDisabled} styles={full}
        minValue={st.min ?? undefined} maxValue={st.max ?? undefined} step={st.step ?? undefined}
        formatOptions={st.plain ? {useGrouping: false} : st.type === 'float' ? {maximumFractionDigits: 3} : undefined}
        onChange={v => onChange(Number.isNaN(v) ? st.default : v)} />
    );
  }
  if (st.type === 'list') {
    return st.key === 'extensions'
      ? <CsvField value={value} onChange={onChange} labelled={labelled} isDisabled={isDisabled} />
      : <ListField value={value} onChange={onChange} labelled={labelled} isDisabled={isDisabled} />;
  }
  if (st.suggest?.length) {
    return (
      <ComboBox {...labelled} allowsCustomValue inputValue={value ?? ''} onInputChange={onChange} isDisabled={isDisabled} styles={full}>
        {st.suggest.map(x => <ComboBoxItem key={x} id={x}>{x}</ComboBoxItem>)}
      </ComboBox>
    );
  }
  return <TextField {...labelled} value={value ?? ''} onChange={onChange} isDisabled={isDisabled} styles={full} />;
}

function ModelField({value, onChange, labelled, isDisabled}: {value: string; onChange: (v: string) => void; labelled: any; isDisabled: boolean}) {
  let [models, setModels] = useState<string[]>([]);
  let [busy, setBusy] = useState(false);
  return (
    <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
      <ComboBox {...labelled} allowsCustomValue inputValue={value || ''} onInputChange={onChange} isDisabled={isDisabled}
        styles={style({flexGrow: 1, minWidth: 0})}>
        {models.map(m => <ComboBoxItem key={m} id={m}>{m}</ComboBoxItem>)}
      </ComboBox>
      <ActionButton isPending={busy} isDisabled={isDisabled} onPress={async () => {
        setBusy(true);
        try {
          let list: string[] = (await get('/api/ai/models')).models || [];
          setModels(list);
          ToastQueue.neutral(list.length ? `${list.length} models: pick one from the list` : 'The provider listed no models', {timeout: 3000});
        } catch (e: any) {
          ToastQueue.negative(e.message);
        } finally {
          setBusy(false);
        }
      }}><Text>List models</Text></ActionButton>
    </div>
  );
}

function ListField({value, onChange, labelled, isDisabled}: {value: any; onChange: (v: string[]) => void; labelled: any; isDisabled: boolean}) {
  let list: string[] = Array.isArray(value) ? value : [];
  let [text, setText] = useState(list.join('\n'));
  let parse = (t: string) => t.split('\n').map(x => x.trim()).filter(Boolean);
  useEffect(() => {  // reset / discard from outside
    if (!same(parse(text), list)) {
      setText(list.join('\n'));
    }
  }, [JSON.stringify(list)]);  // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <TextArea {...labelled} value={text} isDisabled={isDisabled} styles={style({width: 'full'})} description="One per line"
      onChange={t => {
        setText(t);
        onChange(parse(t));
      }} />
  );
}

function CsvField({value, onChange, labelled, isDisabled}: {value: any; onChange: (v: string[]) => void; labelled: any; isDisabled: boolean}) {
  let list: string[] = Array.isArray(value) ? value : [];
  let [text, setText] = useState(list.join(', '));
  let parse = (t: string) => t.split(',').map(x => x.trim().replace(/^\./, '')).filter(Boolean);
  useEffect(() => {
    if (!same(parse(text), list)) {
      setText(list.join(', '));
    }
  }, [JSON.stringify(list)]);  // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <TextArea {...labelled} value={text} isDisabled={isDisabled} styles={style({width: 'full'})} description="Separated by commas"
      onChange={t => {
        setText(t);
        onChange(parse(t));
      }} />
  );
}

function ToolsEditor({value, onChange, isDisabled}: {value: Tool[]; onChange: (v: Tool[]) => void; isDisabled: boolean}) {
  let put = (i: number, patchTo: Partial<Tool>) => onChange(value.map((t, j) => (j === i ? {...t, ...patchTo} : t)));
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {value.map((t, i) => (
        <div key={i} className={style({display: 'grid', gridTemplateColumns: {default: ['minmax(0, 1fr)'], md: ['160px', '160px', 'minmax(0, 1fr)', 'auto']}, gap: 8, alignItems: 'end'})}>
          <TextField label="Name" value={t.name || ''} onChange={v => put(i, {name: v})} isDisabled={isDisabled} />
          <Picker label="Step" value={t.step || 'restore'} onChange={k => put(i, {step: String(k)})} isDisabled={isDisabled}>
            {REPAIR_STEPS.map(x => <PickerItem key={x} id={x}>{x}</PickerItem>)}
          </Picker>
          <TextField label="Command" value={t.command || ''} onChange={v => put(i, {command: v})} isDisabled={isDisabled}
            placeholder="python infer.py -i {in} -o {out}"
            validate={v => (v && (!v.includes('{in}') || !v.includes('{out}')) ? 'It needs {in} and {out}' : null)} />
          <ActionButton isQuiet aria-label={`Remove ${t.name || 'this tool'}`} isDisabled={isDisabled}
            onPress={() => onChange(value.filter((_, j) => j !== i))}><Delete /></ActionButton>
        </div>
      ))}
      <div>
        <ActionButton isDisabled={isDisabled} onPress={() => onChange([...value, {name: '', step: 'restore', command: ''}])}>
          <Add /><Text>Add a tool</Text>
        </ActionButton>
      </div>
    </div>
  );
}

function PeerRemotesEditor({value, onChange, isDisabled}: {value: PeerRemote[]; onChange: (v: PeerRemote[]) => void; isDisabled: boolean}) {
  let nodes = useApi<{nodes: {id: string; name: string}[]}>('/api/nodes');
  let storage = useApi<{remotes: {name: string; part_of: string | null}[]}>('/api/storage');
  let peers = nodes.data?.nodes || [];
  let remotes = (storage.data?.remotes || []).filter(r => !r.part_of).map(r => r.name);
  let put = (i: number, patchTo: Partial<PeerRemote>) => onChange(value.map((t, j) => (j === i ? {...t, ...patchTo} : t)));
  let known = (id: string) => peers.some(p => p.id === id);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {value.map((t, i) => (
        <div key={i} className={style({display: 'grid', gridTemplateColumns: {default: ['minmax(0, 1fr)'], md: ['minmax(0, 1fr)', 'minmax(0, 1fr)', 'auto']}, gap: 8, alignItems: 'end'})}>
          <Picker label="Node" value={t.node || null} placeholder={peers.length ? 'Choose one' : 'Add a node first'} isDisabled={isDisabled}
            onChange={k => put(i, {node: String(k)})}>
            {[...peers.map(p => ({id: p.id, name: p.name || p.id.slice(0, 7)})),
              ...(t.node && !known(t.node) ? [{id: t.node, name: t.node.slice(0, 7)}] : [])].map(p => (
              <PickerItem key={p.id} id={p.id}>{p.name}</PickerItem>
            ))}
          </Picker>
          <ComboBox label="Remote" allowsCustomValue inputValue={t.remote || ''} onInputChange={v => put(i, {remote: v})} isDisabled={isDisabled}
            description="An rclone remote rooted where that node keeps its files">
            {remotes.map(r => <ComboBoxItem key={r} id={r}>{r}</ComboBoxItem>)}
          </ComboBox>
          <ActionButton isQuiet aria-label="Remove this node's remote" isDisabled={isDisabled}
            onPress={() => onChange(value.filter((_, j) => j !== i))}><Delete /></ActionButton>
        </div>
      ))}
      <div>
        <ActionButton isDisabled={isDisabled} onPress={() => onChange([...value, {node: '', remote: ''}])}>
          <Add /><Text>Add a node's remote</Text>
        </ActionButton>
      </div>
    </div>
  );
}

function AskSection() {
  return (
    <section id={ASK_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Chats</h2>
        <span className="fu-muted">What Chats may use besides your recordings: folders on this computer, web searches, more models. Saved apart from the settings above (ask.json and, for keys, ask-secrets.json).</span>
      </div>
      <AskSettings />
    </section>
  );
}

function McpSection() {
  return (
    <section id={MCP_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">MCP and remote access</h2>
        <span className="fu-muted">Open Fusion on your phone or another computer, give AI assistants its MCP server, and the Cloudflare tunnel both use. Saved apart from the settings above (remote-app.json and mcp.json; passwords and tokens in secrets.yml).</span>
      </div>
      <McpSettings />
    </section>
  );
}

function MattermostSection() {
  return (
    <section id={MATTERMOST_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Mattermost</h2>
        <span className="fu-muted">Channels read into your library, and questions asked of Fusion from Mattermost. Saved apart from the settings above (mattermost.json; tokens in secrets.yml, beside the AI key).</span>
      </div>
      <MattermostSettings />
    </section>
  );
}

function TelegramSection() {
  return (
    <section id={TELEGRAM_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Telegram</h2>
        <span className="fu-muted">Fusion’s alerts and failed-file warnings sent to your own Telegram bot, and questions asked of Fusion from Telegram. Saved apart from the settings above (telegram.json; the bot’s token in secrets.yml, beside the AI key).</span>
      </div>
      <TelegramSettings />
    </section>
  );
}

function CaptureSection() {
  return (
    <section id={CAPTURE_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Screen capture</h2>
        <span className="fu-muted">Record your screen (and, for meetings, the microphone) on this computer only. Off until you start it; pause any time; password managers and private windows aren’t recorded. Saved apart from the settings above (capture.json).</span>
      </div>
      <CaptureSettings />
    </section>
  );
}

function MailSection() {
  return (
    <section id={MAIL_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Email accounts</h2>
        <span className="fu-muted">Inboxes Fusion watches, like watched folders: each new message is read (left unread in your mail app), its attachments go on to their own flows, its text is searchable and the people in it are linked to the people Fusion knows. Saved apart from the settings above (mail.json; passwords in mail-secrets.json or your system’s password store).</span>
      </div>
      <MailSettings />
    </section>
  );
}

function MeshSection() {
  return (
    <section id={MESH_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Mesh</h2>
        <span className="fu-muted">A private network for your phones, laptops and other Fusion machines, compatible with Nebula: Fusion is its certificate authority. Add a device, scan its codes in Mobile Nebula, and revoke it in one click if it’s lost. Saved apart from the settings above (mesh.json; the keys in mesh-ca.key and mesh-host.key, or your system’s password store).</span>
      </div>
      <MeshSettings />
    </section>
  );
}

function PhonesSection() {
  return (
    <section id={PHONES_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">iPhone and iPad</h2>
        <span className="fu-muted">The Fusion app opens your library and adds to it; its keyboard brings your dictionary, snippets and a search of your archive to any app. Each device is paired once with a code, and stops working here the moment you unpair it. Saved apart from the settings above (phones.json).</span>
      </div>
      <PhoneSettings />
    </section>
  );
}

function SyncSection() {
  return (
    <section id={SYNC_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Sync between devices</h2>
        <span className="fu-muted">Keep your dictionary, clipboard history and search index the same on your computers through iCloud Drive. You choose what goes, and it’s locked before it leaves. Saved apart from the settings above (sync.json).</span>
      </div>
      <SyncSettings />
    </section>
  );
}

function YourFields() {
  return (
    <section id={FIELDS_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Fields</h2>
        <span className="fu-muted">Your own fields, a set for each kind of thing. Changing a field’s type keeps the values that fit it.</span>
      </div>
      <FieldSettings />
    </section>
  );
}

type SecretStore = {store: 'os' | 'file'; os_store: string; in_store: string[]; on_disk: string[]; error: string | null};

/** Secrets: kept in the system's own store (Keychain, Credential Manager, Secret Service) or in files; one press moves them. */
function SecretsCard() {
  let res = useApi<SecretStore>('/api/settings/secret-store');
  let [busy, setBusy] = useState(false);
  let st = res.data;
  if (!st) return null;
  let inOs = st.store === 'os';
  let move = async () => {
    setBusy(true);
    try {
      let now = await put<SecretStore>('/api/settings/secret-store', {store: inOs ? 'file' : 'os'});
      res.setData(now);
      ToastQueue.positive(now.store === 'os' ? `Your keys and tokens are now in ${now.os_store}.` : 'Your keys and tokens are back in files only you can read.', {timeout: 5000});
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'Nothing moved.', {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="fu-section" data-attn="medium" aria-label="Secrets" style={{gap: 8}}>
      <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap'})}>
        <h2 className={style({font: 'heading', margin: 0})}>Secrets</h2>
        <Button variant="secondary" size="S" isPending={busy} onPress={move}>{inOs ? 'Keep them in files' : `Move them to ${st.os_store}`}</Button>
      </div>
      <span className={style({font: 'body', color: 'neutral-subdued'})}>
        {inOs
          ? `API keys, tokens and Fusion’s own keys are kept in ${st.os_store}, not in files.`
          : `API keys, tokens and Fusion’s own keys are in files in Fusion’s folder that only you can read. They are safer in ${st.os_store}.`}
      </span>
    </section>
  );
}

type SettingsStore = {store: 'native' | 'file'; where: string; native_place: string; available: boolean};

/** Where the settings above are kept: config.yml, or the system's own preferences (a plist on macOS, the registry on Windows). */
function SettingsStoreCard() {
  let res = useApi<SettingsStore>('/api/settings/store');
  let [busy, setBusy] = useState(false);
  let st = res.data;
  if (!st || !st.available) return null;
  let native = st.store === 'native';
  let move = async () => {
    setBusy(true);
    try {
      let now = await put<SettingsStore>('/api/settings/store', {store: native ? 'file' : 'native'});
      res.setData(now);
      ToastQueue.positive(now.store === 'native' ? `Your settings are now in ${now.where}.` : `Your settings are back in ${now.where}.`, {timeout: 5000});
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'Nothing moved.', {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="fu-section" data-attn="medium" aria-label="Where settings are kept" style={{gap: 8}}>
      <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap'})}>
        <h2 className={style({font: 'heading', margin: 0})}>Where settings are kept</h2>
        <Button variant="secondary" size="S" isPending={busy} onPress={move}>{native ? 'Keep them in config.yml' : 'Move them to the system’s preferences'}</Button>
      </div>
      <span className={style({font: 'body', color: 'neutral-subdued'})}>
        {native ? `In ${st.where}, one value a setting.` : `In ${st.where}. The system’s own place is ${st.native_place}.`}
      </span>
    </section>
  );
}

/** Music: how many recordings are kept apart from the library, and the way to them. */
function MusicCard() {
  let res = useApi<{conversation: number; mixed: number; music: number}>('/api/classes');
  let n = res.data;
  return (
    <section className="fu-section" data-attn="medium" aria-label="Music" style={{gap: 8}}>
      <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap'})}>
        <h2 className={style({font: 'heading', margin: 0})}>Music</h2>
        <LinkButton variant="secondary" size="S" href="/settings/music">Open the music list</LinkButton>
      </div>
      <span className={style({font: 'body', color: 'neutral-subdued'})}>
        Recordings that are music are kept out of the library, search, people, the graph and the dashboard, and listed on their own.
      </span>
      {n && (
        <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'center', font: 'ui-sm'})}>
          <span className={style({display: 'inline-flex', gap: 8, alignItems: 'center'})}><ClassBadge value="conversation" />{n.conversation.toLocaleString()}</span>
          <span className={style({display: 'inline-flex', gap: 8, alignItems: 'center'})}><ClassBadge value="mixed" />{n.mixed.toLocaleString()}</span>
          <span className={style({display: 'inline-flex', gap: 8, alignItems: 'center'})}><ClassBadge value="music" />{n.music.toLocaleString()}</span>
        </div>
      )}
    </section>
  );
}
