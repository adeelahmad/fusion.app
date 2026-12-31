import '@react-spectrum/s2/page.css';
import {StrictMode} from 'react';
import {createRoot} from 'react-dom/client';
import {App} from './App';
import {tidyToasts} from './toasts';

tidyToasts();

// Errors in the app go to the API's log (System > Logs > api.log), a few at most.
let reported = 0;
function report(message: string, stack?: string) {
  if (/ResizeObserver loop|Script error\.?$/.test(message) || reported++ > 20) {
    return; // the browser's own harmless notices, not errors of the app
  }
  fetch('/api/logs/client', {method: 'POST', headers: {'Content-Type': 'application/json', 'X-Fusion': '1', 'X-Pytts': '1'}, credentials: 'same-origin',
    body: JSON.stringify({message, stack, url: window.location.pathname + window.location.search})}).catch(() => {});
}
window.addEventListener('error', e => report(String(e.message || e.error), e.error?.stack));
window.addEventListener('unhandledrejection', e => {
  let r: any = e.reason;
  if (r?.name === 'AbortError' || r?.name === 'ApiError' || r?.status !== undefined) {
    return; // the API's own answers are shown where they happen
  }
  report(String(r?.message || r), r?.stack);
});

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>
);
