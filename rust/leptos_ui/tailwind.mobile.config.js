/** @type {import('tailwindcss').Config} */
// Phone stylesheet config: the desktop config plus the phone shell sources and
// the system font stack. Used only by build-mobile.sh for output-mobile.css.
const base = require("./tailwind.config.js");

module.exports = {
  ...base,
  // Everything the desktop scans, plus src/mobile (which the desktop config
  // leaves out so the phone shell never changes the desktop stylesheet).
  content: ["./src/**/*.rs", "../shared_ui/src/**/*.rs"],
  theme: {
    ...base.theme,
    extend: {
      ...base.theme.extend,
      // Phones use the system fonts: the web fonts the desktop page loads are
      // blocked by the CSP (font-src 'self' data:) and need a network
      // connection (plan K7, decision D8).
      fontFamily: {
        sans: ["-apple-system", "BlinkMacSystemFont", "Segoe UI", "Roboto", "Helvetica Neue", "Arial", "sans-serif"],
        display: ["-apple-system", "BlinkMacSystemFont", "Segoe UI", "Roboto", "Helvetica Neue", "Arial", "sans-serif"],
      },
    },
  },
};
