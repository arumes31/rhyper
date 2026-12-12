// noVNC is an ES module; app.js is a classic script, so hand RFB over on window.
import RFB from "./vendor/novnc/core/rfb.js";
window.RFB = RFB;
