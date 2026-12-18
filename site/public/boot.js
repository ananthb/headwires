(function () {
  "use strict";

  if (!window.Elm || !window.Elm.Main) return;

  var app = window.Elm.Main.init({});

  if (app && app.ports && app.ports.copyText) {
    app.ports.copyText.subscribe(function (text) {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).catch(function () {});
      }
    });
  }

  if (app && app.ports && app.ports.scrollDeviceIntoView) {
    app.ports.scrollDeviceIntoView.subscribe(function (elementId) {
      var attempts = 0;
      var prefersReducedMotion =
        window.matchMedia &&
        window.matchMedia("(prefers-reduced-motion: reduce)").matches;

      function tryScroll() {
        var container = document.getElementById("device-list");
        var el = document.getElementById(elementId);
        if (container && el) {
          var cRect = container.getBoundingClientRect();
          var eRect = el.getBoundingClientRect();
          var offsetInContainer = eRect.top - cRect.top + container.scrollTop;
          var targetTop = Math.max(
            0,
            offsetInContainer - (container.clientHeight - eRect.height) / 2
          );
          container.scrollTo({
            top: targetTop,
            behavior: prefersReducedMotion ? "auto" : "smooth",
          });
        } else if (attempts < 10) {
          attempts += 1;
          requestAnimationFrame(tryScroll);
        }
      }

      requestAnimationFrame(tryScroll);
    });
  }
})();
