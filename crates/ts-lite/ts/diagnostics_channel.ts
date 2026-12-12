export type ChannelSubscriber = (message: any, name: string) => void;

export class Channel {
  name: string;
  _subscribers: ChannelSubscriber[] = [];

  constructor(name: string) {
    this.name = name;
  }

  get hasSubscribers(): boolean {
    return this._subscribers.length > 0;
  }

  subscribe(onMessage: ChannelSubscriber): void {
    this._subscribers.push(onMessage);
  }

  unsubscribe(onMessage: ChannelSubscriber): boolean {
    for (let i = 0; i < this._subscribers.length; i++) {
      if (this._subscribers[i] === onMessage) {
        this._subscribers.splice(i, 1);
        return true;
      }
    }
    return false;
  }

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

export function channel(name: string): Channel {
  const existing = channels.get(name);
  if (existing !== undefined) {
    return existing;
  }
  const ch = new Channel(name);
  channels.set(name, ch);
  return ch;
}

export function hasSubscribers(name: string): boolean {
  const ch = channels.get(name);
  return ch !== undefined && ch.hasSubscribers;
}

export function subscribe(name: string, onMessage: ChannelSubscriber): void {
  channel(name).subscribe(onMessage);
}

export function unsubscribe(name: string, onMessage: ChannelSubscriber): boolean {
  const ch = channels.get(name);
  if (ch === undefined) return false;
  return ch.unsubscribe(onMessage);
}

export default {
  Channel,
  channel,
  hasSubscribers,
  subscribe,
  unsubscribe,
};
