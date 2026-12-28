// Safari runs this in the page when Fusion is picked from Share, and only then: the page as it's shown, also one that's
// only for the person signed in. Nothing in the page is changed. Read by ios/src/share.rs.
var ExtensionPreprocessingJS = {
  run: function (given) {
    var page = document.documentElement.cloneNode(true);
    // (its programs, and the hidden fields that hold a site's own codes, aren't what the person sees)
    page.querySelectorAll("script, noscript, input[type=hidden], input[type=password]").forEach(function (e) {
      e.remove();
    });
    var head = page.querySelector("head");
    if (head && !head.querySelector("base")) {
      // (so its pictures are still found)
      var base = document.createElement("base");
      base.href = document.baseURI;
      head.insertBefore(base, head.firstChild);
    }
    given.completionFunction({ address: document.URL, html: "<!doctype html>\n" + page.outerHTML });
  },
};
