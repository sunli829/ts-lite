function _setTimeout(callback: () => void, delay?: number): number {
  return setTimeout(callback, delay !== undefined ? delay : 0);
}

function _clearTimeout(id?: number): void {
  clearTimeout(id);
}

function _setInterval(callback: () => void, delay?: number): number {
  return setInterval(callback, delay !== undefined ? delay : 1);
}

function _clearInterval(id?: number): void {
  clearInterval(id);
}

export function setImmediate(callback: () => void): number {
  return setTimeout(callback, 0);
}

export function clearImmediate(id?: number): void {
  clearTimeout(id);
}

export {
  _setTimeout as setTimeout,
  _clearTimeout as clearTimeout,
  _setInterval as setInterval,
  _clearInterval as clearInterval,
};

class TimersModule {
  setTimeout(callback: () => void, delay?: number): number {
    return _setTimeout(callback, delay);
  }
  clearTimeout(id?: number): void {
    _clearTimeout(id);
  }
  setInterval(callback: () => void, delay?: number): number {
    return _setInterval(callback, delay);
  }
  clearInterval(id?: number): void {
    _clearInterval(id);
  }
  setImmediate(callback: () => void): number {
    return setImmediate(callback);
  }
  clearImmediate(id?: number): void {
    clearImmediate(id);
  }
}

export default new TimersModule();
