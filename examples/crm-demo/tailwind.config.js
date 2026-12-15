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
