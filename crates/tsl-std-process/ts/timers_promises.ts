function _setTimeout<T = undefined>(delay?: number, value?: T): Promise<T> {
  return new Promise<T>((resolve) => {
    setTimeout(() => {
      resolve(value as T);
    }, delay !== undefined ? delay : 0);
  });
}

function _setImmediate<T = undefined>(value?: T): Promise<T> {
  return _setTimeout<T>(0, value);
}

export { _setTimeout as setTimeout, _setImmediate as setImmediate };

class TimersPromises {
  setTimeout<T = undefined>(delay?: number, value?: T): Promise<T> {
    return _setTimeout<T>(delay, value);
  }
  setImmediate<T = undefined>(value?: T): Promise<T> {
    return _setImmediate<T>(value);
  }
}

export default new TimersPromises();
