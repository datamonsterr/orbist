import QRCode from 'qrcode';
import listings from '../../packaging/store-listings.json' with { type: 'json' };
import { storeLinks } from './stores.mjs';

export const mobileQR = await QRCode.toString('https://datamonsterr.github.io/orbist/docs/mobile/', {
  type: 'svg', errorCorrectionLevel: 'M',
}).then(svg => svg.replace('<svg ', '<svg role="img" aria-label="Scan to open the Orbist mobile guide" width="164" height="164" '));

const code = (url, label) => QRCode.toString(url, { type: 'svg', errorCorrectionLevel: 'M' })
  .then(svg => svg.replace('<svg ', `<svg role="img" aria-label="${label}" width="164" height="164" `));

export const storeBlock = (await Promise.all(storeLinks(listings).map(async ({ name, url }) => url
  ? `<p><a href="${url}">Get Orbist for ${name}</a></p>${await code(url, `Orbist for ${name} store code`)}`
  : `<p>${name}: store download pending.</p>`))).join('');
