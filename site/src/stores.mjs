const STORES = [
  ['ios', 'iPhone and iPad', /^https:\/\/apps\.apple\.com\/(?:[a-z]{2}\/)?app\/(?:[\w-]+\/)?id\d+$/],
  ['android', 'Android', /^https:\/\/play\.google\.com\/store\/apps\/details\?id=dev\.orbist\.android$/],
];

export function storeLinks(listings) {
  return STORES.map(([key, name, listing]) => {
    const url = listings[key] ?? null;
    if (url !== null && !listing.test(url)) throw new Error(`Invalid ${name} store listing: ${url}`);
    return { name, url };
  });
}
