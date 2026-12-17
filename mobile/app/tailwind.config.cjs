/** @type {import('tailwindcss').Config} */
module.exports = {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  darkMode: ["selector", '[data-theme="dark"]'],
  theme: {
    extend: {
      colors: {
        rd: {
          action: "var(--rd-action)",
          "action-hover": "var(--rd-action-hover)",
          "on-action": "var(--rd-on-action)",
          bg: "var(--rd-bg)",
          surface: "var(--rd-surface)",
          raised: "var(--rd-raised)",
          hover: "var(--rd-hover)",
          text: "var(--rd-text)",
          muted: "var(--rd-muted)",
          faint: "var(--rd-text-faint)",
          line: "var(--rd-line)",
          success: "var(--rd-success)",
          warning: "var(--rd-warning)",
          danger: "var(--rd-danger)",
          "success-soft": "var(--rd-success-soft)",
          "warning-soft": "var(--rd-warning-soft)",
          "danger-soft": "var(--rd-danger-soft)",
          "info-soft": "var(--rd-info-soft)",
          brand: "var(--rd-brand)",
          soft: "var(--rd-soft)",
        },
      },
      fontFamily: {
        ui: ["RelayDesk Inter", "-apple-system", "BlinkMacSystemFont", "Segoe UI", "PingFang SC", "Microsoft YaHei", "sans-serif"],
        code: ["ui-monospace", "SFMono-Regular", "Consolas", "monospace"],
      },
      borderRadius: {
        control: "10px",
        panel: "18px",
      },
    },
  },
  plugins: [],
};
