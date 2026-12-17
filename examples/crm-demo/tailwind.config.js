/** @type {import('tailwindcss').Config} */
module.exports = {
  darkMode: "class",
  content: [
    "./index.html",
    "./src/**/*.rs",
    "../../crates/admin-ui/src/**/*.rs",
    "../../crates/admin-grid/src/**/*.rs",
    "../../crates/admin-leptos/src/**/*.rs",
    "../../crates/admin-dashboard/src/**/*.rs",
    "../../crates/admin-macros/src/**/*.rs",
    "../../examples/crm-shared/src/**/*.rs",
  ],
  theme: {
    extend: {
      colors: {
        // Semantic tokens — see the :root / .dark blocks in input.css.
        surface: "rgb(var(--ra-surface) / <alpha-value>)",
        panel: "rgb(var(--ra-panel) / <alpha-value>)",
        muted: "rgb(var(--ra-muted) / <alpha-value>)",
        line: "rgb(var(--ra-line) / <alpha-value>)",
        ink: "rgb(var(--ra-ink) / <alpha-value>)",
        subtle: "rgb(var(--ra-subtle) / <alpha-value>)",
        positive: "rgb(var(--ra-positive) / <alpha-value>)",
        warning: "rgb(var(--ra-warning) / <alpha-value>)",
        danger: "rgb(var(--ra-danger) / <alpha-value>)",
        "danger-fg": "var(--ra-danger-fg)",
        "danger-text": "rgb(var(--ra-danger-text) / <alpha-value>)",
        "positive-text": "rgb(var(--ra-positive-text) / <alpha-value>)",
        accent: "var(--ra-accent)",
        "accent-hover": "var(--ra-accent-hover)",
        "accent-fg": "var(--ra-accent-fg)",
      },
      fontFamily: {
        sans: ["Inter", "ui-sans-serif", "system-ui", "sans-serif"],
        mono: ["JetBrains Mono", "ui-monospace", "monospace"],
      },
      boxShadow: {
        "2xs": "0 1px 0 0 rgb(0 0 0 / 0.03)",
        xs: "0 1px 2px 0 rgb(0 0 0 / 0.05)",
      },
      keyframes: {
        "pulse-soft": {
          "0%, 100%": { opacity: "1" },
          "50%": { opacity: "0.45" },
        },
      },
      animation: {
        "pulse-soft": "pulse-soft 1.6s ease-in-out infinite",
      },
    },
  },
  plugins: [],
};
