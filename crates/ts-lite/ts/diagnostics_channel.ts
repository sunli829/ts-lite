/**
 * Named publish/subscribe channels for lightweight diagnostic instrumentation
 * via `tsl:diagnostics_channel`.
 *
 * Publishers obtain a {@link Channel} with {@link channel}, check
 * {@link Channel.hasSubscribers} to avoid unnecessary work when unobserved, and
 * broadcast payloads with {@link Channel.publish}.
 *
 * @example
 * ```ts
 * import { channel, subscribe } from "tsl:diagnostics_channel";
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
export type ChannelSubscriber = (message: any, name: string) => void;

/**
 * A named diagnostic channel that delivers published messages synchronously
 * to all registered subscribers.
 *
 * @example
 * ```ts
 * import { channel } from "tsl:diagnostics_channel";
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
   * Registers a subscriber callback to be invoked on future {@link Channel.publish} calls.
   *
   * @param onMessage - Callback receiving `(message, name)` on each publication.
   */
  subscribe(onMessage: ChannelSubscriber): void {
    this._subscribers.push(onMessage);
  }

  /**
   * Removes the first matching subscriber callback previously added with
   * {@link Channel.subscribe}.
   *
   * @param onMessage - The subscriber callback to remove.
   * @returns `true` if the subscriber was found and removed, otherwise `false`.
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
   * @param message - The diagnostic payload to broadcast.
   */
  publish(message: any): void {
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
 * if it does not already exist.
 *
 * @param name - The channel name.
 * @returns The {@link Channel} associated with `name`.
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
 * Checks whether a named channel exists and has at least one active subscriber.
 *
 * @param name - The channel name to check.
 * @returns `true` if the channel has subscribers, otherwise `false`.
 */
export function hasSubscribers(name: string): boolean {
  const ch = channels.get(name);
  return ch !== undefined && ch.hasSubscribers;
}

/**
 * Subscribes a callback to the named channel, creating the channel if needed.
 *
 * @param name - The channel name to subscribe to.
 * @param onMessage - Callback invoked when messages are published to the channel.
 */
export function subscribe(name: string, onMessage: ChannelSubscriber): void {
  channel(name).subscribe(onMessage);
}

/**
 * Unsubscribes a callback from the named channel.
 *
 * @param name - The channel name to unsubscribe from.
 * @param onMessage - The subscriber callback to remove.
 * @returns `true` if the channel existed and the subscriber was removed, otherwise `false`.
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
