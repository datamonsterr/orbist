import assert from 'node:assert/strict';
import test from 'node:test';
import listings from '../packaging/store-listings.json' with { type: 'json' };
import { storeLinks } from './src/stores.mjs';

const ios = 'https://apps.apple.com/us/app/orbist/id1234567890';
const android = 'https://play.google.com/store/apps/details?id=dev.orbist.android';

test('unpublished stores are pending', () => {
  assert.deepEqual(storeLinks({ ios: null, android: null }).map(store => store.url), [null, null]);
});

test('each store accepts only its own HTTPS listing', () => {
  assert.deepEqual(storeLinks({ ios, android }).map(store => store.url), [ios, android]);
  for (const wrong of [
    { ios: android, android: null },
    { ios: null, android: ios },
    { ios: 'http://apps.apple.com/app/id1', android: null },
    { ios: 'https://apps.apple.com.example.org/app/id1', android: null },
    { ios: null, android: `${android}.other` },
    { ios: null, android: `${android}&pair=secret` },
  ]) assert.throws(() => storeLinks(wrong), /listing/);
});

test('the committed listings are valid', () => {
  storeLinks(listings);
});
