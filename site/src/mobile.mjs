import QRCode from 'qrcode';

export const mobileQR = await QRCode.toString('https://datamonsterr.github.io/orbist/docs/mobile/', {
  type: 'svg', errorCorrectionLevel: 'M',
}).then(svg => svg.replace('<svg ', '<svg role="img" aria-label="Scan to open the Orbist mobile guide" width="164" height="164" '));
