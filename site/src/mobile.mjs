import { publicBase } from './base.mjs';
import QRCode from 'qrcode';
import listings from '../../packaging/store-listings.json' with { type: 'json' };
import { renderStores } from './stores.mjs';

export const mobileQR = await QRCode.toString(publicBase + '/docs/mobile/', {
  type: 'svg', errorCorrectionLevel: 'M',
}).then(svg => svg.replace('<svg ', '<svg role="img" aria-label="Scan to open the Orbist mobile guide" width="164" height="164" '));

const code = (url, label) => QRCode.toString(url, { type: 'svg', errorCorrectionLevel: 'M' })
  .then(svg => svg.replace('<svg ', `<svg role="img" aria-label="${label}" width="164" height="164" `));

export const storeBlock = await renderStores(listings, code);
