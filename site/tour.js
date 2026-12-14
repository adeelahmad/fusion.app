// The scroll tour (see site/tour.css). Chapters are <li class="tc"> in #tour; their <img data-fx data-fy data-z>
// are the screens (fx, fy: the point to zoom to, in % of the picture; z: how far). The first screen may carry
// data-tiles, its parts as [x, y, w, h] in %: those parts start exploded on a tilted plane and come together.
// Scroll position becomes a time u: the assembly, then a fixed step per screen, then the ending. Every frame is
// worked out from u alone, so scrolling back plays it backwards.
(()=>{
const T=document.getElementById('tour');
if(!T||matchMedia('(prefers-reduced-motion: reduce)').matches||!window.requestAnimationFrame)return;
const A=1.5,STEP=.72,END=1.5;
const chs=[...T.querySelectorAll('.tc')],shots=[],seg=[];
let U=0;
for(const c of chs){
  const ims=[...c.querySelectorAll('.tc-shots img')],u0=U;
  if(!ims.length)U+=c.classList.contains('tc-intro')?A:END;
  for(const im of ims){shots.push({im,u0:U,fx:+im.dataset.fx||50,fy:+im.dataset.fy||50,z:+im.dataset.z||1.5});U+=STEP}
  seg.push([u0,U]);
}
if(!shots.length)return;
const N=shots.length,UE=seg[seg.length-1][0];
const mk=(t,c,h)=>{const e=document.createElement(t);if(c)e.className=c;if(h)e.innerHTML=h;return e};
const head=T.querySelector('.tour-head'),list=T.querySelector('.tour-ch');
const stage=mk('div','tour-stage'),grid=mk('div','tour-grid'),caps=mk('div','tour-caps');
const intro=mk('div','tour-intro','<h2>Every part of Fusion, in one loop.</h2><p>Scroll to put it together</p>');
intro.setAttribute('aria-hidden','true');
const device=mk('div','tour-device'),bezel=mk('div','tour-bezel'),plane=mk('div','tour-plane'),tiles=mk('div','tour-tiles');
const screen=mk('div','tour-screen'),cam=mk('div','tour-cam'),hl=mk('div','tour-hl'),mosaic=mk('div','tour-mosaic'),base=mk('div','tour-base');
mosaic.setAttribute('aria-hidden','true');
const bar=mk('div','tour-bar','<i></i>'),dots=mk('ol','tour-dots');
// the first screen, in parts: a whole copy underneath, then each part at its own height above it
const first=shots[0].im,src=first.currentSrc||first.src;
let parts=[];try{parts=JSON.parse(first.dataset.tiles||'[]')}catch(e){parts=[]}
parts.unshift([0,0,100,100]);
const LIFT=[[0,0,0],[-4,-30,150],[-14,-8,110],[10,-14,190],[-16,10,240],[18,6,170],[-10,18,120],[14,22,210],[6,-20,90]];
const tl=parts.map(([x,y,w,h],i)=>{
  const t=mk('div','tour-tile');
  Object.assign(t.style,{left:x+'%',top:y+'%',width:w+'%',height:h+'%',backgroundImage:`url("${src}")`,
    backgroundSize:`${1e4/w}% ${1e4/h}%`,backgroundPosition:`${w<100?x/(100-w)*100:0}% ${h<100?y/(100-h)*100:0}%`});
  if(!i)t.style.boxShadow='none';
  tiles.append(t);return {t,l:LIFT[i%LIFT.length]};
});
for(const s of shots){cam.append(s.im);s.im.loading='eager';const m=mk('img');m.src=s.im.currentSrc||s.im.src;m.alt='';m.loading='lazy';mosaic.append(m);s.m=m}
screen.append(cam,hl,mosaic);plane.append(tiles,screen);device.append(bezel,plane,base);
chs.forEach((c,i)=>{const li=mk('li'),a=mk('a'),h=c.querySelector('h3');a.href='#'+c.id;a.textContent=h?h.textContent:'';
  a.setAttribute('aria-label','Go to: '+a.textContent);a.addEventListener('click',ev=>{ev.preventDefault();go(seg[i][0]+(i?.02:0))});li.append(a);dots.append(li)});
list.parentNode.insertBefore(stage,list);caps.append(list);grid.append(device,caps,dots);stage.append(bar,intro,grid);
T.classList.add('live');
const cl=x=>x<0?0:x>1?1:x,sm=x=>{x=cl(x);return x*x*(3-2*x)},mix=(a,b,t)=>a+(b-a)*t;
let H=1,dirty=true,last=-1;
function layout(){H=stage.offsetHeight;T.style.height=head.offsetHeight+(U+1)*H+'px';dirty=true}
const base0=()=>T.getBoundingClientRect().top+window.scrollY+head.offsetHeight;
function go(u){window.scrollTo({top:base0()+u*H,behavior:'smooth'})}
function draw(){
  const u=Math.min(U,Math.max(0,(window.scrollY-base0())/H));
  if(u===last&&!dirty)return;last=u;dirty=false;
  // 1. assembly: the tilted plane lies flat, the parts drop into place, the laptop appears round them
  const a=sm((u-.15)/(A-.45)),flat=1-a;
  plane.style.transform=flat>.001?`rotateX(${(52*flat).toFixed(2)}deg) rotateZ(${(-28*flat).toFixed(2)}deg) scale(${mix(.72,1,a).toFixed(4)}) translateY(${(14*flat).toFixed(2)}%)`:'';
  tl.forEach(({t,l},i)=>{const k=sm((u-.25-i*.05)/(A-.65));
    t.style.transform=`translate3d(${(l[0]*(1-k)).toFixed(2)}%,${(l[1]*(1-k)).toFixed(2)}%,${(l[2]*(1-k)).toFixed(1)}px)`;
    t.style.opacity=(u>=A?0:mix(i?.4:.25,1,sm((u-.2)/(A-.6)))).toFixed(3)});
  intro.style.opacity=(1-sm((u-.55)/.4)).toFixed(3);
  const dev=sm((u-(A-.5))/.4);bezel.style.opacity=base.style.opacity=dev.toFixed(3);
  screen.style.opacity=u>=A-.02?1:0;
  // 2. the screens, one after another: each fades up, zooms to its point under a highlight, then the next
  let z=1,ox=50,oy=50,glow=0;
  shots.forEach((s,i)=>{
    const l=u-s.u0;let o;
    if(i===0)o=l<STEP?1:1-sm((l-STEP)/.14);
    else o=sm((l+.14)/.14)*(l<STEP?1:1-sm((l-STEP)/.14));
    if(i===N-1&&l>=0)o=1;
    s.im.style.opacity=o.toFixed(3);
    s.im.style.transform=l<0?`translateY(${(3*(1-sm((l+.14)/.14))).toFixed(2)}%)`:'';
    if(l>=0&&l<STEP){const b=sm((l-.1)/.2)*(1-sm((l-.5)/.18));z=1+(s.z-1)*b;ox=s.fx;oy=s.fy;glow=b}
  });
  cam.style.transformOrigin=`${ox}% ${oy}%`;cam.style.transform=z>1.001?`scale(${z.toFixed(4)})`:'';
  // the highlight sits on the zoom point; zooming about that point keeps it still
  hl.style.opacity=glow.toFixed(3);
  const hw=26,hh=17;Object.assign(hl.style,{left:Math.min(100-hw,Math.max(0,ox-hw/2))+'%',top:Math.min(100-hh,Math.max(0,oy-hh/2))+'%',width:hw+'%',height:hh+'%'});
  // 3. the ending: every screen tiles the display
  const g=sm((u-UE)/.8);mosaic.style.opacity=g.toFixed(3);
  shots.forEach((s,i)=>{const k=sm((u-UE-.1-i*.025)/.5);s.m.style.opacity=k.toFixed(3);s.m.style.transform=`scale(${mix(.6,1,k).toFixed(3)})`});
  let c=seg.findIndex(([p,q])=>u>=p&&u<q);if(c<0)c=chs.length-1;
  if(u<A*.6)c=-1;
  chs.forEach((el,i)=>el.classList.toggle('on',i===c));
  [...dots.querySelectorAll('a')].forEach((d,i)=>d.classList.toggle('on',i===Math.max(c,0)));
  bar.firstChild.style.transform=`scaleX(${(u/U).toFixed(4)})`;
}
let raf=0;const req=()=>{if(!raf)raf=requestAnimationFrame(()=>{raf=0;draw()})};
addEventListener('scroll',req,{passive:true});
addEventListener('resize',()=>{layout();req()});
layout();draw();addEventListener('load',()=>{layout();req()});
})();
