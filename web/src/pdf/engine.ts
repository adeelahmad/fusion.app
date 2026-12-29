// pdf.js (Mozilla, Apache-2.0), loaded only when a PDF is opened. Everything it needs beside its own code (character
// maps, the standard fonts, its picture decoders) is in the app under /pdf (vite.config.ts), so nothing is fetched
// from anywhere else. The scripts a PDF can carry are never run.

export type Lib = typeof import('pdfjs-dist/legacy/build/pdf.mjs');
export type Viewer = typeof import('pdfjs-dist/legacy/web/pdf_viewer.mjs');
export type PdfDocument = import('pdfjs-dist/legacy/build/pdf.mjs').PDFDocumentProxy;

let ready: Promise<{lib: Lib; viewer: Viewer}> | null = null;

export function engine() {
  if (!ready) {
    ready = (async () => {
      let lib = await import('pdfjs-dist/legacy/build/pdf.mjs');
      // (the viewer takes the library from here)
      (globalThis as any).pdfjsLib = lib;
      let viewer = await import('pdfjs-dist/legacy/web/pdf_viewer.mjs');
      // (the version keeps a browser from using the worker of an older Fusion)
      lib.GlobalWorkerOptions.workerSrc = `/pdf/worker.js?v=${lib.version}`;
      return {lib, viewer};
    })();
    ready.catch(() => {
      ready = null;  // (asked again next time)
    });
  }
  return ready;
}

/** Opens the PDF at `url`. `onPassword` is asked for a locked one's password, `again` once one was wrong. */
export async function openPdf(url: string, onPassword?: (give: (password: string) => void, again: boolean) => void) {
  let {lib, viewer} = await engine();
  let task = lib.getDocument({
    url,
    cMapUrl: '/pdf/cmaps/',
    cMapPacked: true,
    standardFontDataUrl: '/pdf/standard_fonts/',
    wasmUrl: '/pdf/wasm/',
    iccUrl: '/pdf/iccs/'
  });
  if (onPassword) {
    task.onPassword = (give: (password: string) => void, why: number) => onPassword(give, why === lib.PasswordResponses.INCORRECT_PASSWORD);
  }
  return {lib, viewer, task};
}
