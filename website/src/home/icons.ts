// One set of line icons for every picture: 24 units, 1.75 wide.
const lines = {
  down: '<path d="M6 9l6 6 6-6"/>',
  reply: '<path d="M9 17l-5-5 5-5M20 18v-2a4 4 0 0 0-4-4H4"/>',
  forward: '<path d="M15 17l5-5-5-5M4 18v-2a4 4 0 0 1 4-4h12"/>',
  mail: '<rect x="2" y="4" width="20" height="16" rx="3"/><path d="M22 7l-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 7"/>',
  trash: '<path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M10 11v6M14 11v6"/>',
  back: '<path d="M15 18l-6-6 6-6"/>',
  check: '<path d="M20 6L9 17l-5-5"/>',
  find: '<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>',
  plus: '<path d="M5 12h14M12 5v14"/>',
  shift: '<path d="M12 4l8 8.5h-4.2V19H8.2v-6.5H4z"/>',
  erase: '<path d="M9 5.5h10a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H9L3 12zM11.5 9.5l5 5M16.5 9.5l-5 5"/>',
  up: '<path d="M5 12l7-7 7 7M12 19V5"/>',
};
export const icon = (name: keyof typeof lines, size = 18) =>
  `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">${lines[name]}</svg>`;
