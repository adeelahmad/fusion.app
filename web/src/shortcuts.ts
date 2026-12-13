// App-wide keyboard shortcuts.
import {useEffect} from 'react';
import {navigate} from './router';

/** ⌘, on a Mac and Ctrl+, elsewhere: the usual key for an app's settings. */
export function isSettingsKey(e: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>, mac: boolean): boolean {
  return e.key === ',' && (mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && !e.altKey && !e.shiftKey;
}

/** ⌘, (Ctrl+, on Windows and Linux) opens Fusion's Settings page rather than the browser's own settings. The
 * desktop app's menu has the same key (Fusion › Settings…), which reaches the page the same way. */
export function useSettingsShortcut() {
  useEffect(() => {
    let mac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
    let key = (e: KeyboardEvent) => {
      if (isSettingsKey(e, mac)) {
        e.preventDefault();
        navigate('/settings');
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, []);
}
