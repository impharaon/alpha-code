// 粗估一段文字占多少 token(#2000 上下文弹层按类显示「万」):中日韩字符大约一字一个,其余大约四个字符一个。
// 只用来给人看大小,不做计费、不做截断。
const WIDE = /[⺀-鿿가-힯豈-﫿＀-￯]/u

export function estimateTokens(text: string): number {
  let wide = 0
  let other = 0
  for (const char of text) {
    if (WIDE.test(char)) wide++
    else other++
  }
  return wide + Math.ceil(other / 4)
}
