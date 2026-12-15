// An email resource's page shows the message like a document (headers, text, attachments) with who it's about,
// through its Inbox row (ADR-122); an email that came another way (a watched folder) is added to the Inbox as it's
// first asked for.
import {lazy, Suspense} from 'react';
import {qs, useApi} from '../api';
import {Loading, Section} from '../components/Page';
import type {InboxItem} from '../pages/InboxPage';

const Reader = lazy(() => import('../pages/InboxPage').then(m => ({default: m.Reader})));

export function EmailOf({target}: {target: string}) {
  let res = useApi<{items: InboxItem[]}>(`/api/mail/inbox${qs({show: 'all', resource: target, limit: 1})}`);
  let item = res.data?.items[0];
  if (!res.data) {
    return <Loading />;
  }
  if (!item) {
    return null;
  }
  return (
    <Section title="The email">
      <Suspense fallback={<Loading />}>
        <Reader id={item.id} onChange={res.reload} inLibrary />
      </Suspense>
    </Section>
  );
}
