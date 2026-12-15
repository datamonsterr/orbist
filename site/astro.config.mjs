import { unified } from '@astrojs/markdown-remark';
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { base, origin, publicBase } from './src/base.mjs';
import { mobileQR, storeBlock } from './src/mobile.mjs';

function mobileCode() {
  return tree => {
    for (const node of tree.children) {
      if (node.type === 'code') node.value = node.value.replaceAll('https://datamonsterr.github.io/orbist/', publicBase + '/');
      if (node.type === 'html' && node.value.trim() === '<!-- mobile-qr -->') node.value = mobileQR;
      if (node.type === 'html' && node.value.trim() === '<!-- store-links -->') node.value = storeBlock;
    }
  };
}

export default defineConfig({
  site: origin,
  base,
  trailingSlash: 'always',
  markdown: { processor: unified({ remarkPlugins: [mobileCode] }) },
  integrations: [
    starlight({
      title: 'orbist',
      favicon: '/favicon.svg',
      logo: { src: './public/favicon.svg' },
      customCss: ['./src/styles/orbist.css'],
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/datamonsterr/orbist' }],
      sidebar: [
        { label: 'Start', items: ['docs', 'docs/principles', 'docs/installation'] },
        { label: 'Using Orbist', items: ['docs/headless', 'docs/settings', 'docs/mobile'] },
        { label: 'Releases', items: ['docs/updates', 'docs/whats-new'] },
      ],
    }),
  ],
});
