// d3-force-3d has no types of its own: the parts the map's layout worker uses (the same API as d3-force, plus z).
declare module 'd3-force-3d' {
  export interface SimNode {
    index?: number;
    x?: number; y?: number; z?: number;
    vx?: number; vy?: number; vz?: number;
    fx?: number | null; fy?: number | null; fz?: number | null;
    [key: string]: any;
  }
  export interface SimLink {source: number | SimNode; target: number | SimNode; index?: number; [key: string]: any}
  export interface Force {(alpha: number): void; initialize?: (nodes: SimNode[], ...args: any[]) => void; [key: string]: any}
  export interface Simulation {
    tick(iterations?: number): Simulation;
    stop(): Simulation;
    restart(): Simulation;
    nodes(): SimNode[];
    nodes(nodes: SimNode[]): Simulation;
    alpha(): number;
    alpha(a: number): Simulation;
    alphaMin(a: number): Simulation;
    alphaDecay(): number;
    alphaDecay(a: number): Simulation;
    alphaTarget(): number;
    alphaTarget(a: number): Simulation;
    velocityDecay(a: number): Simulation;
    numDimensions(n: number): Simulation;
    force(name: string): any;
    force(name: string, force: any): Simulation;
    on(type: string, fn: ((...args: any[]) => void) | null): Simulation;
  }
  export function forceSimulation(nodes?: SimNode[], numDimensions?: number): Simulation;
  export function forceManyBody(): any;
  export function forceLink(links?: SimLink[]): any;
  export function forceCenter(x?: number, y?: number, z?: number): any;
  export function forceCollide(radius?: number | ((n: SimNode, i: number) => number)): any;
  export function forceX(x?: number | ((n: SimNode, i: number) => number)): any;
  export function forceY(y?: number | ((n: SimNode, i: number) => number)): any;
  export function forceZ(z?: number | ((n: SimNode, i: number) => number)): any;
  export function forceRadial(radius: number, x?: number, y?: number, z?: number): any;
}
