(function () {
  "use strict";

  if (!window.Elm || !window.Elm.Main) return;

  var node = document.getElementById("app");
  if (!node) return;

  var app = window.Elm.Main.init({ node: node });

  if (app.ports && app.ports.copyText) {
    app.ports.copyText.subscribe(function (text) {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).catch(function () {});
      }
    });
  }
})();
