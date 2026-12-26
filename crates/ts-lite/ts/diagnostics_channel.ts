/**
 * Named publish/subscribe channels for lightweight diagnostic instrumentation
 * via `diagnostics_channel`.
 *
 * Publishers obtain a {@link Channel} with {@link channel}, check
 * {@link Channel.hasSubscribers} to avoid unnecessary work when unobserved, and
 * broadcast payloads with {@link Channel.publish}.
 *
 * @example
 * ```ts
 * import { channel, subscribe } from "diagnostics_channel";
 *
 * subscribe("http:request", (msg, name) => {
 *   console.log(name, msg);
 * });
 *
 * const ch = channel("http:request");
 * if (ch.hasSubscribers) {
 *   ch.publish({ method: "GET", path: "/" });
 * }
 * ```
 *
 * @module
 */

/**
 * Callback function invoked whenever a message is published to a {@link Channel}.
 *
 * @param message - The payload passed to {@link Channel.publish}.
 * @param name - The name of the channel on which the message was published.
 */
export type ChannelSubscriber = (message: unknown, name: string) => void;

/**
 * A named diagnostic channel that delivers published messages synchronously
 * to all registered subscribers.
 *
 * @example
 * ```ts
 * import { channel } from "diagnostics_channel";
 *
 * const dbChannel = channel("db:query");
 * dbChannel.subscribe((msg) => console.log(msg));
 * dbChannel.publish({ sql: "SELECT 1" });
 * ```
 */
export class Channel {
  /** The unique name identifying this channel. */
  name: string;
  _subscribers: ChannelSubscriber[] = [];

  /**
   * Creates a new {@link Channel} with the given name.
   *
   * Prefer {@link channel} to retrieve or create a shared named channel from
   * the global registry.
   *
   * @param name - The channel name.
   */
  constructor(name: string) {
    this.name = name;
  }

  /**
   * Whether at least one subscriber is currently registered on this channel.
   *
   * @returns `true` if one or more subscribers are attached, otherwise `false`.
   */
  get hasSubscribers(): boolean {
    return this._subscribers.length > 0;
  }

  /**
   * Registers a subscriber callback to be invoked synchronously on every future
   * {@link Channel.publish} call.
   *
   * Subscribers are invoked in registration order. Registering the same callback
   * multiple times invokes it multiple times per publication.
   *
   * @param onMessage - Callback receiving `(message, name)` on each publication.
   * @example
   * ```ts
   * import { channel } from "diagnostics_channel";
   *
   * const ch = channel("cache:hit");
   * ch.subscribe((msg, name) => {
   *   console.log(name, msg.key);
   * });
   * ch.publish({ key: "user:42" });
   * ```
   */
  subscribe(onMessage: ChannelSubscriber): void {
    this._subscribers.push(onMessage);
  }

  /**
   * Removes the first matching subscriber callback previously added with
   * {@link Channel.subscribe}.
   *
   * If the same function was subscribed more than once, only its first
   * occurrence is removed.
   *
   * @param onMessage - The subscriber callback to remove.
   * @returns `true` if the subscriber was found and removed, otherwise `false`.
   * @example
   * ```ts
   * import { channel } from "diagnostics_channel";
   *
   * const ch = channel("jobs:done");
   * const handler = (msg: unknown) => console.log(msg);
   * ch.subscribe(handler);
   * ch.unsubscribe(handler); // true
   * ch.unsubscribe(handler); // false
   * ```
   */
  unsubscribe(onMessage: ChannelSubscriber): boolean {
    for (let i = 0; i < this._subscribers.length; i++) {
      if (this._subscribers[i] === onMessage) {
        this._subscribers.splice(i, 1);
        return true;
      }
    }
    return false;
  }

  /**
   * Publishes `message` synchronously to a snapshot of all current subscribers.
   *
   * Because the subscriber list is snapshotted before iteration, subscribing or
   * unsubscribing inside a callback does not affect the current broadcast. Check
   * {@link Channel.hasSubscribers} first when constructing `message` is expensive.
   *
   * @param message - The diagnostic payload to broadcast.
   * @example
   * ```ts
   * import { channel } from "diagnostics_channel";
   *
   * const ch = channel("http:client");
   * if (ch.hasSubscribers) {
   *   ch.publish({ url: "https://example.com", status: 200 });
   * }
   * ```
   */
  publish(message: unknown): void {
    const subs: ChannelSubscriber[] = [];
    for (let i = 0; i < this._subscribers.length; i++) {
      subs.push(this._subscribers[i]);
    }
    for (let i = 0; i < subs.length; i++) {
      subs[i](message, this.name);
    }
  }
}

const channels: Map<string, Channel> = new Map<string, Channel>();

/**
 * Returns the shared {@link Channel} for `name`, creating and registering it
 * in the global channel registry if it does not already exist.
 *
 * Subsequent calls with the same `name` return the exact same {@link Channel}
 * instance so publishers and subscribers can coordinate by channel name without
 * sharing object references.
 *
 * @param name - The unique channel name (e.g. `"http:request"`, `"db:query"`).
 * @returns The shared {@link Channel} associated with `name`.
 * @example
 * ```ts
 * import { channel } from "diagnostics_channel";
 *
 * const a = channel("app:startup");
 * const b = channel("app:startup");
 * // a === b
 * ```
 */
export function channel(name: string): Channel {
  const existing = channels.get(name);
  if (existing !== undefined) {
    return existing;
  }
  const ch = new Channel(name);
  channels.set(name, ch);
  return ch;
}

/**
 * Checks whether a named channel exists in the registry and has at least one
 * active subscriber.
 *
 * Unlike {@link channel}, this does not allocate or register a new channel if
 * none exists for `name`, making it a fast guard before building diagnostic
 * payloads.
 *
 * @param name - The channel name to check.
 * @returns `true` if the channel exists and has subscribers, otherwise `false`.
 * @example
 * ```ts
 * import { hasSubscribers, subscribe, channel } from "diagnostics_channel";
 *
 * hasSubscribers("metrics"); // false
 * subscribe("metrics", () => {});
 * hasSubscribers("metrics"); // true
 * ```
 */
export function hasSubscribers(name: string): boolean {
  const ch = channels.get(name);
  return ch !== undefined && ch.hasSubscribers;
}

/**
 * Subscribes a callback to the named channel, creating the channel in the
 * global registry if it does not yet exist.
 *
 * Equivalent to `channel(name).subscribe(onMessage)`.
 *
 * @param name - The channel name to subscribe to.
 * @param onMessage - Callback invoked synchronously with `(message, name)` when
 *   messages are published to the channel.
 * @example
 * ```ts
 * import { subscribe, channel } from "diagnostics_channel";
 *
 * subscribe("auth:login", (msg, name) => {
 *   console.log(`[${name}] user=${msg.user}`);
 * });
 * channel("auth:login").publish({ user: "alice" });
 * ```
 */
export function subscribe(name: string, onMessage: ChannelSubscriber): void {
  channel(name).subscribe(onMessage);
}

/**
 * Unsubscribes a previously registered callback from the named channel.
 *
 * Removes only the first matching occurrence of `onMessage`. Returns `false`
 * without creating the channel if `name` has never been registered.
 *
 * @param name - The channel name to unsubscribe from.
 * @param onMessage - The subscriber callback to remove.
 * @returns `true` if the channel existed and the subscriber was removed, otherwise `false`.
 * @example
 * ```ts
 * import { subscribe, unsubscribe } from "diagnostics_channel";
 *
 * const onMsg = (msg: unknown) => console.log(msg);
 * subscribe("net:connect", onMsg);
 * const removed = unsubscribe("net:connect", onMsg); // true
 * ```
 */
export function unsubscribe(name: string, onMessage: ChannelSubscriber): boolean {
  const ch = channels.get(name);
  if (ch === undefined) return false;
  return ch.unsubscribe(onMessage);
}

/** Default export bundling the diagnostics channel class and registry functions. */
export default {
  Channel,
  channel,
  hasSubscribers,
  subscribe,
  unsubscribe,
};
