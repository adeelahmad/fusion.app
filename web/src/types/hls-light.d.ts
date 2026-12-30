// hls.js gives types for the whole of it only; the light build is the same without what Fusion doesn't use.
declare module 'hls.js/light' {
  export {default} from 'hls.js';
}
