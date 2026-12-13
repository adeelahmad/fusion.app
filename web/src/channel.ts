// A collection's name as a channel in the side bar: lower case, words joined by hyphens ("Family dinners" →
// family-dinners); letters of any script stay.
export function channel(name: string) {
  return name.normalize('NFKC').toLocaleLowerCase().trim()
    .replace(/[\s_/]+/g, '-').replace(/[^\p{L}\p{N}-]+/gu, '').replace(/-{2,}/g, '-').replace(/^-|-$/g, '') || 'collection';
}
