// Curvexa website: picks the visitor's system for the main download button, and the
// narrow-screen menu. Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
(function () {
  var base = "https://github.com/kishangeo/curvexa/releases/latest/download/";
  var files = {
    windows: { file: "Curvexa-Windows-x64-setup.exe", label: "Download for Windows" },
    mac: { file: "Curvexa-macOS-AppleSilicon.dmg", label: "Download for macOS" },
    linux: { file: "Curvexa-Linux-x86_64.AppImage", label: "Download for Linux" }
  };
  var ua = navigator.userAgent || "";
  var os = /Windows/i.test(ua) ? "windows" : /Mac/i.test(ua) ? "mac" : /Linux|X11/i.test(ua) && !/Android/i.test(ua) ? "linux" : null;

  // Main button: straight to this system's file; elsewhere it goes to the download page.
  document.querySelectorAll("[data-download-main]").forEach(function (a) {
    if (!os) return;
    a.href = base + files[os].file;
    var label = a.querySelector("[data-label]");
    if (label) label.textContent = files[os].label;
  });
  // Download page: the card for this system stands out.
  if (os) {
    var card = document.getElementById("dl-" + os);
    if (card) card.classList.add("here");
  }

  var toggle = document.querySelector(".menu-toggle");
  var links = document.querySelector("nav.links");
  if (toggle && links) {
    toggle.addEventListener("click", function () {
      var open = links.classList.toggle("open");
      toggle.setAttribute("aria-expanded", open ? "true" : "false");
    });
  }
})();
