// Automate › Plugin pages: the pages your plugins bring, and one of them open (ADR-162).
import {Empty, Page, PageHeader} from '../components/Page';
import {List, Row} from '../place/parts';
import {navigate} from '../router';
import {PluginFrame, useScreens} from './PluginFrame';

export default function PluginPages({plugin, page}: {plugin?: string; page?: string}) {
  let {pages} = useScreens();
  if (plugin && page) {
    let s = pages.find(p => p.plugin === plugin && p.id === page);
    return (
      <Page width="full">
        <PageHeader title={s?.title || page} description={s ? `From the plugin ${s.plugin_name}. ${s.doc}` : undefined}
          before={<a href="/plugin-pages" onClick={e => {
            if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
              e.preventDefault();
              navigate('/plugin-pages');
            }
          }}>‹ Plugin pages</a>} />
        <PluginFrame key={`${plugin}/${page}`} plugin={plugin} screen={page} title={s?.title || page} fill />
      </Page>
    );
  }
  return (
    <Page>
      <PageHeader title="Plugin pages" description="Pages your plugins bring. Each runs in a frame of its own and sees only what you allowed its plugin in Settings › Plugins." />
      {pages.length
        ? <List>{pages.map(p => <Row key={`${p.plugin}/${p.id}`} title={p.title} meta={`${p.plugin_name}${p.doc ? ` · ${p.doc}` : ''}`}
            href={`/plugin-pages/${p.plugin}/${p.id}`} />)}</List>
        : <Empty title="No plugin pages yet">A plugin with pages of its own lists them here. Add plugins in Settings › Plugins or from the Marketplace.</Empty>}
    </Page>
  );
}
