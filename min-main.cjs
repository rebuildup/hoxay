const { app, BrowserWindow } = require('electron');
app.whenReady().then(() => {
  const w = new BrowserWindow({ width: 800, height: 600, webPreferences: { offscreen: false } });
  w.loadURL('about:blank');
});
