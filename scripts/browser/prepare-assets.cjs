'use strict';
const fs = require('node:fs');
const path = require('node:path');

function prepareAssets(frontend) {
  const read = file => fs.readFileSync(path.join(frontend, file), 'utf8');
  const styles = [];
  const scripts = [];
  // Keep the desktop source order. Inline the original styles so Firefox can
  // paint the document without waiting on independent TLS stylesheet requests.
  let html = read('index.html').replace('<script src="/compat/browser-entry.js"></script>', '');
  html = html.replace(/<link rel="stylesheet" href="([^"]+)">/g, (_, file) => {
    const source = read(file).replace(/url\((['"]?)([^)'"]+)\1\)/g, (whole, quote, target) => {
      if (/^(?:[a-z][a-z\d+.-]*:|\/|#)/i.test(target)) return whole;
      const asset = path.resolve(frontend, path.dirname(file), target);
      if (path.extname(asset) === '.woff2') {
        // Local fonts are small. Bundling them avoids a second burst of TLS connections on first paint.
        const data = fs.readFileSync(asset).toString('base64');
        return 'url("data:font/woff2;base64,' + data + '")';
      }
      return 'url("' + new URL(target, 'https://local.invalid/' + file).pathname + '")';
    });
    styles.push(source);
    return '';
  });
  html = html.replace(/<script defer src="([^"]+)"><\/script>/g, (_, file) => {
    scripts.push(read(file));
    return '';
  });
  if (!styles.length || !scripts.length) throw Error('No desktop styles or scripts in frontend/index.html');
  if (styles.some(source => /<\/style/i.test(source))) throw Error('Unexpected style terminator');
  html = html.replace('</head>', () => '<style>\n' + styles.join('\n') + '\n</style>\n</head>');
  html = html.replace(/<body([^>]*)>/, '$&<noscript><p role="alert">Хранилище открыто. Для работы с реестром включите JavaScript в браузере и обновите эту страницу.</p></noscript>');
  html = html.replace('</body>', '<script defer src="/browser-app.js"></script>\n</body>');
  fs.writeFileSync(path.join(frontend, 'browser.html'), html);
  fs.writeFileSync(path.join(frontend, 'browser-app.js'), scripts.join('\n;\n'));
}
if (require.main === module) prepareAssets(process.argv[2]);
module.exports = {prepareAssets};
