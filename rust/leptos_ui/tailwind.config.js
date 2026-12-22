/** @type {import('tailwindcss').Config} */
module.exports = {
  // The phone shell (src/mobile) is styled by input-mobile.css and built by
  // tailwind.mobile.config.js; it is left out here so it can never change
  // the desktop stylesheet.
  content: ["./src/**/*.rs", "!./src/mobile/**", "../shared_ui/src/**/*.rs"],
  theme: {
    extend: {
      colors: {
        bg: "var(--color-bg)",
        surface: "var(--color-surface)",
        "surface-elevated": "var(--color-surface-elevated)",
        "text-primary": "var(--color-text-primary)",
        "text-secondary": "var(--color-text-secondary)",
        border: "var(--color-border)",
        input: "var(--color-input)",
        sidebar: "var(--color-sidebar)",
        primary: "var(--color-primary)",
        "primary-hover": "var(--color-primary-hover)",
        "primary-light": "var(--color-primary-light)",
        focus: "var(--color-focus)",
        accent: "var(--color-accent)",
        "accent-light": "var(--color-accent-light)",
        error: "var(--color-error)",
        warning: "var(--color-warning)",
        success: "var(--color-success)",
        info: "var(--color-info)",
        "surface-alpha": "var(--color-surface-alpha)",
        "border-alpha": "var(--color-border-alpha)",
        "input-alpha": "var(--color-input-alpha)",
        "primary-ring": "var(--color-primary-ring)",
        "primary-glow": "var(--color-primary-glow)",
        "primary-tint": "var(--color-primary-tint)",
        "accent-tint": "var(--color-accent-tint)",
        "error-tint": "var(--color-error-tint)",
        "error-border": "var(--color-error-border)",
        "warning-tint": "var(--color-warning-tint)",
        "warning-border": "var(--color-warning-border)",
        "success-tint": "var(--color-success-tint)",
        "info-tint": "var(--color-info-tint)",
        "elevation-1": "var(--elevation-1-bg)",
        "elevation-1-border": "var(--elevation-1-border)",
        "elevation-2": "var(--elevation-2-bg)",
        "elevation-2-border": "var(--elevation-2-border)",
        "elevation-3": "var(--elevation-3-bg)",
        "elevation-3-border": "var(--elevation-3-border)",
      },
      borderRadius: {
        DEFAULT: "var(--radius-base)",
        lg: "var(--radius-lg)",
        sm: "var(--radius-sm)",
      },
      boxShadow: {
        elevated: "var(--shadow-elevated)",
        "elevation-1": "var(--elevation-1-shadow)",
        "elevation-2": "var(--elevation-2-shadow)",
        "elevation-3": "var(--elevation-3-shadow)",
      },
      fontFamily: {
        sans: ["Inter", "system-ui", "sans-serif"],
        display: ["Outfit", "system-ui", "sans-serif"],
      },
      animation: {
        "fade-in": "fadeIn 0.6s ease-out",
        "slide-up": "slideUp 0.4s ease-out",
        "expand-in": "expandIn 0.2s ease-out forwards",
      },
      keyframes: {
        fadeIn: {
          "0%": { opacity: "0", transform: "translateY(10px)" },
          "100%": { opacity: "1", transform: "translateY(0)" },
        },
        slideUp: {
          "0%": { opacity: "0", transform: "translateY(20px)" },
          "100%": { opacity: "1", transform: "translateY(0)" },
        },
        // No opacity here on purpose: WebKit pauses CSS animations while the
        // window is hidden or covered, and a row that starts at opacity 0
        // then stays invisible (the Files spec caught version rows stuck at
        // opacity 0). Only the scale moves, so the content is always visible.
        expandIn: {
          "0%": {
            transform: "scaleY(0.95)",
            transformOrigin: "top",
          },
          "100%": {
            transform: "scaleY(1)",
            transformOrigin: "top",
          },
        },
      },
    },
  },
  plugins: [],
};
