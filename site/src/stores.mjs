const STORES = [
  ['ios', 'iPhone and iPad', /^https:\/\/apps\.apple\.com\/(?:[a-z]{2}\/)?app\/orbist\/id[1-9]\d*$/],
  ['android', 'Android', /^https:\/\/play\.google\.com\/store\/apps\/details\?id=dev\.orbist\.android$/],
];

export function storeLinks(listings) {
  return STORES.map(([key, name, listing]) => {
    const url = listings[key] ?? null;
    if (url !== null && (typeof url !== 'string' || !listing.test(url))) throw new Error(`Invalid ${name} store listing`);
    return { name, url };
  });
}

export async function renderStores(listings, code) {
  return (await Promise.all(storeLinks(listings).map(async ({ name, url }) => url
    ? `<p><a href="${url}">Get Orbist for ${name}</a></p>${await code(url, `Orbist for ${name} store code`)}`
    : `<p>${name}: store download pending.</p>`))).join('');
}
