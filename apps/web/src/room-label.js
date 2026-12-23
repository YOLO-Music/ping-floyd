export const railLabel = (address) =>
  address
    .split(/[-._\s]+/)
    .filter((w) => /\D/.test(w))
    .slice(0, 2)
    .map((w) => [...w][0])
    .join('')
    .toUpperCase() + (address.match(/\d+$/)?.[0].slice(-2) ?? '');
