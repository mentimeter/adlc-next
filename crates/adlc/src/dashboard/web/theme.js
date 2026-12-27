// Sets the saved theme before the page draws, so it does not flash. The page policy allows
// scripts from the server only, so this runs as a file and not inline.
try {
  const theme = localStorage.getItem('adlc-theme');
  document.documentElement.dataset.theme = theme === 'light' || theme === 'dark' ? theme : 'auto';
} catch (_) {
  document.documentElement.dataset.theme = 'auto';
}
