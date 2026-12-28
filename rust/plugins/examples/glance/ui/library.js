// Fusion puts window.fusion in every screen: fusion.api(method, path, body), fusion.about(), fusion.open(path)
const how = document.getElementById('how');
const list = document.getElementById('newest');
fusion.api('GET', '/api/resources?limit=10').then(({resources}) => {
  how.textContent = resources.length ? 'The newest in your library:' : 'Nothing in your library yet.';
  for (const r of resources) {
    const b = document.createElement('button');
    b.textContent = r.title || r.name || r.ref; // textContent, never innerHTML: a file's name is anyone's words
    b.onclick = () => fusion.open(`/resource/${r.ref}`);
    const li = document.createElement('li');
    li.append(b, ` ${r.kind}`);
    list.append(li);
  }
}, e => {
  how.textContent = e.message;
});
