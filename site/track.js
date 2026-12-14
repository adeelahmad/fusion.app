// Website analytics events (docs/analytics.md lists them). Pushed to Google Tag Manager's dataLayer; GTM forwards them
// to Google Analytics. Website only (the app sends nothing unless its user opts in). No names, emails or IP-derived data are sent.
(function(){
  var dl=window.dataLayer=window.dataLayer||[];
  function send(event,p){var o={event:event,page_path:location.pathname};for(var k in p)o[k]=p[k];dl.push(o);}
  function os(){
    var u=(navigator.userAgentData&&navigator.userAgentData.platform)||navigator.platform||navigator.userAgent||'';
    u=u.toLowerCase();
    return /iphone|ipad|ios/.test(u)?'ios':/mac/.test(u)?'macos':/android/.test(u)?'android':/win/.test(u)?'windows':/linux|x11|cros/.test(u)?'linux':'other';
  }
  var REPO=/^https:\/\/github\.com\/adeelahmad\/fusion(\.app)?(\/|$)/i;
  function linkText(a){return (a.getAttribute('aria-label')||a.textContent||'').replace(/\s+/g,' ').trim().slice(0,80);}
  function section(a){var s=a.closest('[id],section[aria-label],nav[aria-label],footer');return s?(s.id||s.getAttribute('aria-label')||s.tagName.toLowerCase()):'';}
  // page type, once per page view
  var p=location.pathname, type=p==='/'||/\/index\.html$/.test(p)&&!/\/docs\//.test(p)?'home':/catalogue\.html$/.test(p)?'catalogue':/mcp\.html$/.test(p)?'mcp':/\/docs\/|privacy|security|contributing/.test(p)?'doc':'other';
  // clicks: downloads, GitHub, other sites, calls to action, in-page navigation
  document.addEventListener('click',function(e){
    var a=e.target.closest&&e.target.closest('a[href]');if(!a)return;
    var href=a.href, text=linkText(a), where=section(a);
    if(REPO.test(href)){
      var rest=href.replace(REPO,'/');
      var asset=(rest.match(/\/releases\/download\/[^/]+\/([^?#]+)/)||[])[1];
      if(asset||/\/releases(\/|$|\?|#)/.test(rest)){
        send('file_download',{link_url:href,link_text:text,file_name:asset||'',release:(rest.match(/\/releases\/(?:tag|download)\/([^/?#]+)/)||[])[1]||'latest',visitor_os:os(),section:where});
      } else {
        var kind=/\/stargazers|\/star/.test(rest)?'star':/\/blob\/|\/tree\//.test(rest)?'file':/\/issues/.test(rest)?'issues':/\/discussions/.test(rest)?'discussions':/\/pulls/.test(rest)?'pulls':'repo';
        send('github_click',{link_url:href,link_text:text,github_target:kind,section:where});
      }
    } else if(a.host&&a.host!==location.host&&/^https?:/.test(href)){
      send('outbound_click',{link_url:href,link_domain:a.host,link_text:text,section:where});
    }
    if(a.matches('.btn,.cta a,.tc-cta a,.topnav a'))send('cta_click',{link_url:href,link_text:text,section:where});
  },true);
  // copying a command (install, clone, MCP config)
  document.addEventListener('copy',function(){
    var s=String(window.getSelection&&getSelection()||''),n=getSelection&&getSelection().anchorNode;
    var inCode=n&&(n.parentElement||n).closest&&(n.parentElement||n).closest('pre,code');
    if(inCode||/\b(git clone|curl|brew|fusion |xattr|npx|cargo)\b/.test(s))
      send('copy_command',{command:s.trim().split('\n')[0].slice(0,100),section:inCode?section(inCode):''});
  });
  // feature search (home page and catalogue), once the visitor stops typing
  // how far down the page, and which tour chapters were reached
  var marks=[25,50,75,100],hit={};
  addEventListener('scroll',function(){
    var d=document.documentElement,pc=(scrollY+innerHeight)/Math.max(d.scrollHeight,1)*100;
    marks.forEach(function(m){if(pc>=m-1&&!hit[m]){hit[m]=1;send('scroll_depth',{percent_scrolled:m,page_type:type});}});
  },{passive:true});
  addEventListener('DOMContentLoaded',function(){
    if(type==='doc'){var h=document.querySelector('h1');send('doc_view',{doc_title:h?h.textContent.trim().slice(0,100):document.title,doc_path:p});}
    var q=document.getElementById('q'),qt;
    if(q)q.addEventListener('input',function(){clearTimeout(qt);qt=setTimeout(function(){var t=q.value.trim();if(t.length>1)send('search',{search_term:t.slice(0,80),search_where:type});},1200);});
    var cs=document.querySelectorAll('#tour .tc[id]'),seen={};if(!cs.length)return;
    function reached(c){var id=c.id;if(seen[id])return;seen[id]=1;var eye=c.querySelector('.tc-eye');
      send('tour_chapter',{chapter:id.replace(/^tour-/,''),chapter_label:eye?eye.textContent.trim():id,chapters_seen:Object.keys(seen).length,chapters_total:cs.length});}
    // the animated tour marks the chapter on screen with class "on"; the plain list (reduced motion, no JS) is watched as it scrolls by
    if('MutationObserver' in window){var mo=new MutationObserver(function(ms){ms.forEach(function(m){if(m.target.classList.contains('on'))reached(m.target);});});
      cs.forEach(function(c){mo.observe(c,{attributes:true,attributeFilter:['class']});});}
    if('IntersectionObserver' in window){var io=new IntersectionObserver(function(es){es.forEach(function(x){
      if(x.isIntersecting&&!document.querySelector('#tour.live'))reached(x.target);});},{threshold:0.4});
      cs.forEach(function(c){io.observe(c);});}
  });
})();
