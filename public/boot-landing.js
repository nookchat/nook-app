// Before the first paint, and from a file: the page allows no inline script.
// The build draws the page about Nook into index.html (scripts/draw-landing.mjs). Somebody with no
// account, in a browser, with no invite in the address, sees it at once in place of the loading
// screen, and src/ui/boot.ts lets the app put the live page in its place when it starts. The same
// test as wantsLanding in src/ui/landing.ts and nameChosen in src/store/identity.ts.
;(function () {
  if (window.nookDesktop || window.Capacitor || window.androidBridge || location.hash) return
  try {
    var name = (localStorage.getItem('nook.name.v1') || '').trim()
    if (name && name !== localStorage.getItem('nook.name.auto.v1')) return
  } catch (e) {
    return
  }
  document.documentElement.classList.add('nook-landing-first')
})()
