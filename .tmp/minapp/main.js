const { app, BrowserWindow } = require("electron");
app.whenReady().then(() => {
  const w = new BrowserWindow({ width: 800, height: 600 });
  w.loadFile("blank.html");
});
