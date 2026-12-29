// A page that breaks while it's drawn says so in its own place, and the rest of Fusion (the places, the search box,
// the player) stays. Without it React takes the whole window away and leaves it blank.
import {Component, ReactNode} from 'react';
import {ErrorNote, Page} from './Page';

export class PageGuard extends Component<{children: ReactNode}, {error: Error | null}> {
  state = {error: null as Error | null};

  static getDerivedStateFromError(error: unknown) {
    return {error: error instanceof Error ? error : new Error(String(error))};
  }

  render() {
    let {error} = this.state;
    if (!error) {
      return this.props.children;
    }
    return (
      <Page>
        <ErrorNote error={`This page couldn’t be shown. The rest of Fusion still works. What went wrong: ${error.message}`}
          onRetry={() => window.location.reload()} />
      </Page>
    );
  }
}
