import identity from '../../packaging/release-identity.json' with { type: 'json' };

const canonical = new URL(identity.baseUrl);
export const origin = process.env.SITE_URL || canonical.origin;
export const base = process.env.SITE_BASE || canonical.pathname;
export const publicBase = new URL(base, origin).href.replace(/\/$/, '');
