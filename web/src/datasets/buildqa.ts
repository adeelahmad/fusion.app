// Build Q&A (ADR-119): chosen recordings and files read by the local question writer and reader (when they weren't
// yet), and every question they answer put in the Grounded Q&A dataset, in the background.
import {post} from '../api';
import {runInBackground} from '../jobs';
import {navigate} from '../router';

/** Starts Build Q&A over these resources (`m<recording>` or `x<file>`). */
export function buildQa(resources: string[]) {
  return runInBackground({
    title: `Building questions and answers from ${resources.length === 1 ? '1 item' : `${resources.length} items`}`,
    request: () => post<{job: string}>('/api/facts/dataset', {resources}),
    done: job => {
      let r = job.result || {};
      return {
        text: `Grounded Q&A: ${r.added ?? 0} questions added${r.dropped ? `, ${r.dropped} changed` : ''}`,
        action: {label: 'Open', run: () => navigate('/datasets/grounded-qa')}
      };
    }
  });
}
