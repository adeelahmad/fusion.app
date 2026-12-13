// The scroll tour (see site/tour.css). Chapters are <li class="tc"> in #tour; their <img data-fx data-fy data-z>
// are the screens (fx, fy: the point to zoom to, in % of the picture; z: how far). Scroll position becomes a time
// u in "screens": the intro, one unit per screen, then the ending. Everything is worked out from u on each frame.
(()=>{
const T=document.getElementById('tour');
if(!T||matchMedia('(prefers-reduced-motion: reduce)').matches||!window.requestAnimationFrame)return;
const INTRO=1.7,ONE=1,END=1.6;
const chs=[...T.querySelectorAll('.tc')],shots=[],seg=[];
let U=0;
for(const c of chs){
  const ims=[...c.querySelectorAll('.tc-shots img')],u0=U;
  if(!ims.length)U+=c.classList.contains('tc-intro')?INTRO:END;
  for(const im of ims){shots.push({im,u0:U,fx:+im.dataset.fx||50,fy:+im.dataset.fy||50,z:+im.dataset.z||1.5});U+=ONE}
  seg.push([u0,U]);
}
const N=shots.length,UE=seg[seg.length-1][0];
const mk=(t,c,h)=>{const e=document.createElement(t);if(c)e.className=c;if(h)e.innerHTML=h;return e};
const head=T.querySelector('.tour-head'),list=T.querySelector('.tour-ch'),stage=mk('div','tour-stage'),copy=mk('div','tour-copy'),view=mk('div','tour-view');
const frame=mk('div','tour-frame','<div class="tf-bar"><i></i><i></i><i></i><span>Fusion, on your computer</span></div>');
const P='M 100,50 C 77,15 55,5 32,18 C -5,39 12,89 44,83 C 67,79 83,53 100,30 C 117,7 145,8 164,24 C 193,49 174,88 146,83 C 125,80 112,64 100,50';
const W5=[['Capture',38,-6],['Understand',40,110],['Connect',100,110],['Learn',160,110],['Repeat',162,-6]];
const loop=mk('div','tour-loop',`<svg viewBox="-40 -14 280 128" aria-hidden="true"><path d="${P}"/>${W5.map(([w,x,y])=>`<text x="${x}" y="${y}">${w}</text>`).join('')}</svg>`);
view.append(frame,loop);
const dots=mk('ol','tour-dots'),bar=mk('div','tour-bar');
chs.forEach((c,i)=>{const li=mk('li'),a=mk('a');a.href='#'+c.id;a.textContent=c.querySelector('h3').textContent;a.setAttribute('aria-label','Go to: '+a.textContent);
  a.addEventListener('click',ev=>{ev.preventDefault();go(seg[i][0]+(i?0.05:0))});li.append(a);dots.append(li)});
list.parentNode.insertBefore(stage,list);copy.append(list);stage.append(copy,view,dots,bar);
for(const s of shots){s.t=mk('div','tile');s.ring=mk('span','ring');s.t.append(s.im,s.ring);s.im.loading='eager';
  s.ring.style.left=s.fx+'%';s.ring.style.top=s.fy+'%';s.im.style.transformOrigin=`${s.fx}% ${s.fy}%`;stage.append(s.t)}
T.classList.add('live');T.style.setProperty('--U',U.toFixed(2));
const path=loop.querySelector('path'),words=[...loop.querySelectorAll('text')],L=path.getTotalLength();
path.style.strokeDasharray=L;
const cl=x=>x<0?0:x>1?1:x,sm=x=>{x=cl(x);return x*x*(3-2*x)},mix=(a,b,t)=>a+(b-a)*t;
let G={},H=1,dirty=true;
function layout(){
  const sr=stage.getBoundingClientRect(),vr=view.getBoundingClientRect(),bh=34;
  H=stage.offsetHeight;T.style.height=head.offsetHeight+(U+1)*H+'px';
  const vw=vr.width,vh=vr.height,w=Math.min(vw*.97,(vh*.94-bh)*1480/1125),h=w*1125/1480;
  const narrow=sr.width<760,fx=vr.left-sr.left+(vw-w)/2,fy=vr.top-sr.top+(narrow?Math.min(16,vh-h-bh):(vh-h-bh)/2);
  Object.assign(frame.style,{left:fx-(vr.left-sr.left)+'px',top:fy-(vr.top-sr.top)+'px',width:w+'px',height:h+bh+'px'});
  const sx=fx,sy=fy+bh,cx=sx+w/2,cy=sy+h/2,W=sr.width;
  // where each screen starts (scattered round the window) and ends (a grid over the window)
  const cols=5,rows=2,gap=narrow?6:12,cw=(w-gap*(cols-1))/cols,ch=cw*1125/1480,gh=rows*ch+gap*(rows-1);
  shots.forEach((s,i)=>{
    Object.assign(s.t.style,{left:sx+'px',top:sy+'px',width:w+'px',height:h+'px'});
    const a=-Math.PI/2+i/N*Math.PI*2+.25,rx=narrow?W*.36:vw*.47,ry=vh*.42,ox=vr.left-sr.left+vw/2,oy=vr.top-sr.top+vh/2;
    s.sc={x:ox+Math.cos(a)*rx-cx,y:oy+Math.sin(a)*ry-cy,s:narrow?.24:.22,r:((i*37)%22)-11};
    const c=i%cols,r=Math.floor(i/cols);
    s.gr={x:sx+c*(cw+gap)+cw/2-cx,y:sy+(h-gh)/2+r*(ch+gap)+ch/2-cy,s:cw/w,r:0};
  });
  dirty=true;
}
const base=()=>T.getBoundingClientRect().top+window.scrollY+head.offsetHeight;
function go(u){window.scrollTo({top:base()+u*H,behavior:'smooth'})}
let last=-1;
function frameAt(){
  const u=Math.min(U,Math.max(0,(window.scrollY-base())/H));
  if(u===last&&!dirty)return;last=u;dirty=false;
  // intro: the loop draws, its words light up, then it gives way to the window
  path.style.strokeDashoffset=L*(1-sm(u/.75));
  words.forEach((t,k)=>t.style.opacity=sm((u-.15-k*.11)/.15));
  loop.style.opacity=1-sm((u-1.05)/.35);
  const g=sm((u-UE)/.9);
  frame.style.opacity=sm((u-(INTRO-.45))/.35)*(1-g);
  shots.forEach((s,i)=>{
    let x=0,y=0,sc=1,r=0,rx=0,o=1,z=1,ring=0;
    if(u<INTRO){
      // scattered pieces fly in and come together into one window
      const k=sm((u-.85-i*.02)/.75);
      x=mix(s.sc.x,0,k);y=mix(s.sc.y,0,k);sc=mix(s.sc.s,1,k);r=mix(s.sc.r,0,k);
      o=sm((u-.3-i*.05)/.3);s.t.style.zIndex=N-i;
    }else{
      s.t.style.zIndex=i;
      const l=u-s.u0;
      if(l<0){const e=sm((l+.32)/.32);y=(1-e)*H*.55;rx=(1-e)*28;sc=.9+.1*e;o=i===0?1:e}
      else if(i<N-1&&l>.68){const v=sm((l-.68)/.32);sc=1-.08*v;y=-v*H*.04;o=1-v}
      const b=sm((l-.18)/.2)*(1-sm((l-.5)/.18));
      z=1+(s.z-1)*b;ring=b;
      if(g>0){x=mix(x,s.gr.x,g);y=mix(y,s.gr.y,g);sc=mix(sc,s.gr.s,g);rx=mix(rx,0,g);o=Math.max(o,sm(g*1.6-i*.06));z=mix(z,1,g);ring*=1-g}
    }
    s.t.style.opacity=o.toFixed(3);
    s.t.style.transform=`translate3d(${x.toFixed(1)}px,${y.toFixed(1)}px,0) perspective(1200px) rotateX(${rx.toFixed(2)}deg) rotate(${r.toFixed(2)}deg) scale(${sc.toFixed(4)})`;
    s.im.style.transform=z>1.001?`scale(${z.toFixed(4)})`:'';
    s.ring.style.opacity=ring.toFixed(3);
  });
  let c=seg.findIndex(([a,b])=>u>=a&&u<b);if(c<0)c=chs.length-1;
  chs.forEach((el,i)=>el.classList.toggle('on',i===c));
  [...dots.querySelectorAll('a')].forEach((a,i)=>a.classList.toggle('on',i===c));
  bar.style.transform=`scaleX(${(u/U).toFixed(4)})`;
}
let raf=0;const tick=()=>{raf=0;frameAt()};const req=()=>{if(!raf)raf=requestAnimationFrame(tick)};
addEventListener('scroll',req,{passive:true});
addEventListener('resize',()=>{layout();req()});
layout();frameAt();
// pictures that arrive late can change nothing in the layout (sizes are fixed), so one more frame is enough
addEventListener('load',()=>{layout();req()});
})();
