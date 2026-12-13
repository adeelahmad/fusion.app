// What this browser keeps for the app, by name (ADR-026): read as `fusion.<name>`, else as `Fusion.<name>` (what the
// app kept before it was renamed), and written as `fusion.<name>`. The old entries are left as they are, so nothing
// is lost and an older version still finds its own. Storage can be refused (a private window, blocked site data):
// then nothing is kept and every read is null.

const PREFIX = 'fusion.';
const LEGACY_PREFIXES = ['Fusion.'];

type Where = 'local' | 'session';

function storage(where: Where): Storage {
  return where === 'session' ? window.sessionStorage : window.localStorage;
}

/** A key as a component was given it (`pytts.file.panels`, `fusion.file.panels`, `file.panels`): its name. */
export function nameOf(key: string): string {
  for (let p of [PREFIX, ...LEGACY_PREFIXES]) {
    if (key.startsWith(p)) {
      return key.slice(p.length);
    }
  }
  return key;
}

/** The value kept under this name (the new name's first), or null. */
export function kept(name: string, where: Where = 'local'): string | null {
  try {
    let s = storage(where);
    for (let p of [PREFIX, ...LEGACY_PREFIXES]) {
      let v = s.getItem(p + name);
      if (v !== null) {
        return v;
      }
    }
  } catch {
    // (nothing kept here)
  }
  return null;
}

/** Keep it (as `fusion.<name>`); false when the browser refused. */
export function keep(name: string, value: string, where: Where = 'local'): boolean {
  try {
    storage(where).setItem(PREFIX + name, value);
    return true;
  } catch {
    return false;
  }
}

/** Forget it, by every name it has had. */
export function forget(name: string, where: Where = 'local') {
  try {
    let s = storage(where);
    for (let p of [PREFIX, ...LEGACY_PREFIXES]) {
      s.removeItem(p + name);
    }
  } catch {
    // (nothing kept here)
  }
}
