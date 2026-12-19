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
  var widgetId = null;
  var mountTimer = null;
  var mountSeq = 0;

  function removeTurnstileWidget() {
    mountSeq += 1;
    if (mountTimer !== null) {
      clearTimeout(mountTimer);
      mountTimer = null;
    }
    if (
      widgetId !== null &&
      window.turnstile &&
      typeof window.turnstile.remove === "function"
    ) {
      try {
        window.turnstile.remove(widgetId);
      } catch (_) {}
    }
    widgetId = null;
  }

  function sendTurnstileError(message) {
    if (app && app.ports && app.ports.turnstileError) {
      app.ports.turnstileError.send(message);
    }
  }

  if (app && app.ports && app.ports.mountTurnstile) {
    app.ports.mountTurnstile.subscribe(function (siteKey) {
      removeTurnstileWidget();
      if (!siteKey) return;

      var seq = mountSeq;
      var attempts = 0;
      var maxAttempts = 300;

      function tryMount() {
        if (seq !== mountSeq) return;
        var slot = document.getElementById("turnstile-slot");
        if (
          window.turnstile &&
          typeof window.turnstile.render === "function" &&
          slot
        ) {
          mountTimer = null;
          try {
            widgetId = window.turnstile.render(slot, {
              sitekey: siteKey,
              theme: "dark",
              size: "flexible",
              appearance: "interaction-only",
              callback: function (token) {
                if (app.ports.turnstileToken) {
                  app.ports.turnstileToken.send(token);
                }
              },
              "expired-callback": function () {
                if (app.ports.turnstileExpired) {
                  app.ports.turnstileExpired.send(null);
                }
              },
              "error-callback": function () {
                sendTurnstileError("Challenge failed to load. Please retry.");
              },
            });
          } catch (_) {
            widgetId = null;
            sendTurnstileError("Challenge failed to load. Please retry.");
          }
        } else if (attempts < maxAttempts) {
          attempts += 1;
          mountTimer = setTimeout(tryMount, 50);
        } else {
          mountTimer = null;
          sendTurnstileError("Challenge failed to load. Please retry.");
        }
      }

      requestAnimationFrame(tryMount);
    });
  }

  if (app && app.ports && app.ports.resetTurnstile) {
    app.ports.resetTurnstile.subscribe(function () {
      if (
        widgetId !== null &&
        window.turnstile &&
        typeof window.turnstile.reset === "function"
      ) {
        try {
          window.turnstile.reset(widgetId);
        } catch (_) {}
      }
    });
  }

  if (app && app.ports && app.ports.unmountTurnstile) {
    app.ports.unmountTurnstile.subscribe(function () {
      removeTurnstileWidget();
    });
  }

  if (app && app.ports && app.ports.triggerDownload) {
    app.ports.triggerDownload.subscribe(function (url) {
      if (url) {
        window.location.assign(url);
      }
    });
  }
})();
