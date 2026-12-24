"use strict";

/**
 * A local stand-in for Universalis: the REST calls and the BSON websocket that
 * the market worker uses, backed by an in-memory market. Point the worker at it
 * with `UNIVERSALIS_URL`.
 *
 * The board and history here are the truth. A live event changes them before it
 * is sent, so a later catch-up pass agrees with what the socket already said.
 */

const http = require("node:http");
const { BSON } = require("bson");
const { WebSocketServer } = require("ws");

const saleView = (sale, worldName) => ({
  hq: sale.hq,
  pricePerUnit: sale.price,
  quantity: sale.quantity,
  timestamp: sale.soldAt,
  onMannequin: false,
  worldName,
  worldID: sale.world,
  buyerName: sale.buyer,
  total: sale.price * sale.quantity,
});

const listingView = (listing, worldName) => ({
  lastReviewTime: listing.reviewedAt,
  pricePerUnit: listing.price,
  quantity: listing.quantity,
  stainID: 0,
  worldName,
  worldID: listing.world,
  creatorName: null,
  creatorID: null,
  hq: listing.hq,
  isCrafted: false,
  listingID: listing.id,
  materia: [],
  onMannequin: false,
  retainerCity: 1,
  retainerID: listing.retainerId,
  retainerName: listing.retainer,
  sellerID: null,
  total: listing.price * listing.quantity,
  tax: 0,
});

// Required by the client's type, unused by Ultros.
const UNUSED_AVERAGES = Object.fromEntries(
  [
    "currentAveragePrice", "currentAveragePriceNQ", "currentAveragePriceHQ",
    "regularSaleVelocity", "nqSaleVelocity", "hqSaleVelocity",
    "averagePrice", "averagePriceNQ", "averagePriceHQ",
    "minPrice", "minPriceNQ", "minPriceHQ",
    "maxPrice", "maxPriceNQ", "maxPriceHQ",
  ].map((name) => [name, 0]),
);

async function startStandIn({ worlds, market }) {
  const byName = new Map(worlds.map((world) => [world.name, world]));
  const byId = new Map(worlds.map((world) => [world.id, world]));
  const sales = [...market.sales];
  let listings = [...market.listings];
  const uploaded = new Map();
  for (const row of [...sales, ...listings]) {
    uploaded.set(`${row.world}:${row.item}`, Date.now());
  }
  const requests = [];
  const sockets = new Map();

  const board = (world, item) => ({
    itemID: item,
    listings: listings
      .filter((row) => row.world === world.id && row.item === item)
      .map((row) => listingView(row, world.name)),
    recentHistory: sales
      .filter((row) => row.world === world.id && row.item === item)
      .map((row) => saleView(row, world.name)),
    lastUploadTime: uploaded.get(`${world.id}:${item}`) ?? 0,
    stackSizeHistogram: {},
    stackSizeHistogramNQ: {},
    stackSizeHistogramHQ: {},
    ...UNUSED_AVERAGES,
  });

  const floor = (world, item, hq) => {
    const prices = listings
      .filter((row) => row.world === world.id && row.item === item && row.hq === hq)
      .map((row) => row.price);
    return prices.length ? { minListing: { world: { price: Math.min(...prices) } } } : { minListing: {} };
  };

  function answer(url) {
    const path = decodeURIComponent(url.pathname);
    if (path === "/api/v2/worlds") {
      return worlds.map(({ id, name }) => ({ id, name }));
    }
    if (path === "/api/v2/data-centers") {
      return [...new Set(worlds.map((world) => world.datacenter))].map((name) => {
        const members = worlds.filter((world) => world.datacenter === name);
        return { name, region: members[0].region, worlds: members.map((world) => world.id) };
      });
    }
    if (path === "/api/v2/extra/stats/most-recently-updated") {
      const world = byName.get(url.searchParams.get("world"));
      if (!world) return undefined;
      const items = [...uploaded]
        .map(([key, at]) => ({ key: key.split(":").map(Number), at }))
        .filter(({ key }) => key[0] === world.id)
        .map(({ key, at }) => ({
          itemID: key[1], lastUploadTime: at, worldID: world.id, worldName: world.name,
        }))
        .sort((a, b) => b.lastUploadTime - a.lastUploadTime);
      return { items: items.slice(0, Number(url.searchParams.get("entries"))) };
    }
    const [aggregated] = path.match(/^\/api\/v2\/aggregated\//) ?? [];
    const [, worldName, ids] =
      path.match(/^\/api\/v2\/(?:aggregated\/)?([^/]+)\/([\d,]+)$/) ?? [];
    const world = byName.get(worldName);
    if (!world) return undefined;
    const items = ids.split(",").map(Number);
    if (aggregated) {
      return {
        results: items.map((itemId) => ({
          itemId, nq: floor(world, itemId, false), hq: floor(world, itemId, true),
        })),
        failedItems: [],
      };
    }
    if (items.length === 1) return board(world, items[0]);
    return {
      itemIDs: items,
      items: Object.fromEntries(items.map((item) => [item, board(world, item)])),
      unresolvedItems: [],
      dcName: null,
    };
  }

  const server = http.createServer((request, response) => {
    const url = new URL(request.url, "http://stand-in");
    requests.push(url.pathname + url.search);
    const body = answer(url);
    response.writeHead(body === undefined ? 404 : 200, { "content-type": "application/json" });
    response.end(JSON.stringify(body ?? { status: 404 }));
  });

  const socketServer = new WebSocketServer({ server, path: "/api/ws" });
  socketServer.on("connection", (socket) => {
    const channels = new Set();
    sockets.set(socket, channels);
    socket.on("message", (data) => {
      const { event, channel } = BSON.deserialize(data);
      if (event === "subscribe") channels.add(channel);
      else channels.delete(channel);
    });
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => sockets.delete(socket));
  });

  /** Send to every subscriber. Fails when nobody would have heard it. */
  function publish(event, world, item, payload) {
    const listeners = [...sockets].filter(([, channels]) => channels.has(event));
    if (listeners.length === 0) throw new Error(`no worker is subscribed to ${event}`);
    uploaded.set(`${world}:${item}`, Date.now());
    const frame = BSON.serialize({ event, item, world, ...payload });
    for (const [socket] of listeners) socket.send(frame);
  }

  const publishSale = (sale) =>
    publish("sales/add", sale.world, sale.item, {
      sales: [saleView(sale, byId.get(sale.world).name)],
    });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    requests,
    sales,
    get listings() {
      return listings;
    },
    subscribed: (...events) =>
      [...sockets.values()].some((channels) => events.every((event) => channels.has(event))),
    sell(sale) {
      sales.push(sale);
      publishSale(sale);
    },
    /** Report a sale again, as Universalis does when a player opens the board. */
    repeat: publishSale,
    list(listing) {
      listings = [...listings, listing];
      publish("listings/add", listing.world, listing.item, {
        listings: [listingView(listing, byId.get(listing.world).name)],
      });
    },
    unlist(listing) {
      listings = listings.filter((row) => row.id !== listing.id);
      publish("listings/remove", listing.world, listing.item, {
        listings: [listingView(listing, byId.get(listing.world).name)],
      });
    },
    async close() {
      for (const socket of sockets.keys()) socket.terminate();
      socketServer.close();
      server.closeAllConnections();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

module.exports = { startStandIn };
