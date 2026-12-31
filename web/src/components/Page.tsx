// Page scaffolding shared by every screen: a heading row with actions, sections, empty and error states.
import {ReactNode} from 'react';
import {plainError} from '../api';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {IllustratedMessage} from '@react-spectrum/s2/IllustratedMessage';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {Button} from '@react-spectrum/s2/Button';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import NoSearchResults from '@react-spectrum/s2/illustrations/linear/NoSearchResults';

/** How much a part of a page asks of you (Fusion Attention): high - the one main thing on this screen (a lifted
 * card); medium - what supports it (an outlined card); low - the rest (on the page itself, no card). */
export type Attn = 'high' | 'medium' | 'low';

/** A page: one column, its sections 40px apart; reading (720), wide (the default, 1080) or full (1440) wide. */
export function Page({children, width}: {children: ReactNode; width?: 'reading' | 'wide' | 'full'}) {
  return <div className="fu-page" data-width={width}>{children}</div>;
}

export function PageHeader({title, description, actions, before}: {title: ReactNode; description?: ReactNode; actions?: ReactNode; before?: ReactNode}) {
  return (
    <header className="fu-head" data-attn="low">
      <div>
        {before}
        <h1 className="fu-h1" style={{overflowWrap: 'anywhere'}}>{title}</h1>
        {description && <div className="fu-sub">{description}</div>}
      </div>
      {actions && <div className="fu-secactions">{actions}</div>}
    </header>
  );
}

/** A part of a page with its heading: a card unless it's low attention. `flush`: its content (a table, a map)
 * runs to the card's edges. */
export function Section({title, actions, children, description, attn = 'medium', flush, label}: {
  title?: ReactNode; actions?: ReactNode; description?: ReactNode; children: ReactNode; attn?: Attn; flush?: boolean; label?: string
}) {
  return (
    <section className="fu-section" data-attn={attn} data-flush={flush || undefined} aria-label={label}>
      {(title || actions || description) && (
        <div className="fu-sechead">
          <div>
            {title && <h2 className="fu-h2">{title}</h2>}
            {description && <span className="fu-secdesc">{description}</span>}
          </div>
          {actions && <div className="fu-secactions">{actions}</div>}
        </div>
      )}
      {children}
    </section>
  );
}

/** A box inside a section (a well: no second border in a card), or a card of its own on the page. */
export function Panel({children}: {children: ReactNode}) {
  return <div className="fu-well">{children}</div>;
}

export function Loading({label = 'Loading'}: {label?: string}) {
  return (
    <div className={style({display: 'flex', justifyContent: 'center', padding: 32})}>
      <ProgressCircle aria-label={label} isIndeterminate />
    </div>
  );
}

export function ErrorNote({error, onRetry}: {error: {message: string} | string | null | undefined; onRetry?: () => void}) {
  if (!error) {
    return null;
  }
  let message = plainError(typeof error === 'string' ? error : error.message);
  return (
    <InlineAlert variant="negative">
      <Heading>That didn't work</Heading>
      <Content>
        <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
          <span>{message}</span>
          {onRetry && <Button variant="secondary" size="S" onPress={onRetry}>Try again</Button>}
        </div>
      </Content>
    </InlineAlert>
  );
}

/** Something to set up before a part of the page can work: a notice, not an error (nothing failed). */
export function Notice({title = 'Before this can run', children}: {title?: string; children: ReactNode}) {
  return (
    <InlineAlert variant="notice">
      <Heading>{title}</Heading>
      <Content>{children}</Content>
    </InlineAlert>
  );
}

export function Empty({title, children, illustration}: {title: string; children?: ReactNode; illustration?: ReactNode}) {
  return (
    <IllustratedMessage>
      {illustration || <NoSearchResults />}
      <Heading>{title}</Heading>
      {children && <Content>{children}</Content>}
    </IllustratedMessage>
  );
}

/** A label and a value, for the facts about a recording, a person or a collection. */
export function Facts({items}: {items: [ReactNode, ReactNode][]}) {
  return (
    <dl className={style({display: 'grid', gridTemplateColumns: ['auto', '1fr'], columnGap: 16, rowGap: 8, margin: 0, font: 'body-sm'})}>
      {items.filter(([, v]) => v !== null && v !== undefined && v !== '').map(([k, v], i) => (
        <div key={i} className={style({display: 'contents'})}>
          <dt className={style({color: 'neutral-subdued'})}>{k}</dt>
          <dd className={style({margin: 0, overflowWrap: 'anywhere'})}>{v}</dd>
        </div>
      ))}
    </dl>
  );
}

export function Stat({label, value, detail}: {label: string; value: ReactNode; detail?: ReactNode}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 120})}>
      <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{label}</span>
      <span className={style({font: 'heading-xl'})}>{value}</span>
      {detail && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{detail}</span>}
    </div>
  );
}
