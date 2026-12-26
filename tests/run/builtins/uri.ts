console.log(encodeURIComponent("a b&c=d/é😀"), encodeURI("http://x.com/a b?q=é#f"));
console.log(decodeURIComponent("a%20b%26c%3Dd%2F%C3%A9%F0%9F%98%80"), decodeURI("a%20b%3F%23"));
try { decodeURIComponent("%E0%A4%A"); } catch (e) { console.log(e instanceof URIError, (e as Error).message); }
console.log(Math.imul(3, 4), Math.imul(0xffffffff, 5), Math.imul(123456789, 987654321), Math.clz32(1), Math.clz32(0), Math.clz32(-1));
console.log(encodeURIComponent(42));
