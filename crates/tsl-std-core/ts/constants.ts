// Node.js-compatible `node:constants` module (POSIX errno, signals, fs & crypto constants).

export const SIGHUP: number = 1;
export const SIGINT: number = 2;
export const SIGQUIT: number = 3;
export const SIGILL: number = 4;
export const SIGABRT: number = 6;
export const SIGFPE: number = 8;
export const SIGKILL: number = 9;
export const SIGSEGV: number = 11;
export const SIGPIPE: number = 13;
export const SIGALRM: number = 14;
export const SIGTERM: number = 15;

export const EPERM: number = 1;
export const ENOENT: number = 2;
export const EACCES: number = 13;
export const EEXIST: number = 17;
export const ENOTDIR: number = 20;
export const EISDIR: number = 21;
export const EINVAL: number = 22;
export const ENOTEMPTY: number = 39;

export const F_OK: number = 0;
export const R_OK: number = 4;
export const W_OK: number = 2;
export const X_OK: number = 1;
export const O_RDONLY: number = 0;
export const O_WRONLY: number = 1;
export const O_RDWR: number = 2;
export const O_CREAT: number = 64;
export const O_TRUNC: number = 512;
export const O_APPEND: number = 1024;
export const S_IFMT: number = 0o170000;
export const S_IFREG: number = 0o100000;
export const S_IFDIR: number = 0o040000;
export const S_IFLNK: number = 0o120000;
export const COPYFILE_EXCL: number = 1;
export const COPYFILE_FICLONE: number = 2;
export const COPYFILE_FICLONE_FORCE: number = 4;

export const RSA_PKCS1_PADDING: number = 1;
export const RSA_NO_PADDING: number = 3;
export const RSA_PKCS1_OAEP_PADDING: number = 4;
export const RSA_PKCS1_PSS_PADDING: number = 6;

export default {
  SIGHUP,
  SIGINT,
  SIGQUIT,
  SIGILL,
  SIGABRT,
  SIGFPE,
  SIGKILL,
  SIGSEGV,
  SIGPIPE,
  SIGALRM,
  SIGTERM,
  EPERM,
  ENOENT,
  EACCES,
  EEXIST,
  ENOTDIR,
  EISDIR,
  EINVAL,
  ENOTEMPTY,
  F_OK,
  R_OK,
  W_OK,
  X_OK,
  O_RDONLY,
  O_WRONLY,
  O_RDWR,
  O_CREAT,
  O_TRUNC,
  O_APPEND,
  S_IFMT,
  S_IFREG,
  S_IFDIR,
  S_IFLNK,
  COPYFILE_EXCL,
  COPYFILE_FICLONE,
  COPYFILE_FICLONE_FORCE,
  RSA_PKCS1_PADDING,
  RSA_NO_PADDING,
  RSA_PKCS1_OAEP_PADDING,
  RSA_PKCS1_PSS_PADDING,
};
