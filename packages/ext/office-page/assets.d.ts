// The bundler reads a style sheet that is imported as text; the types of the library name none.
declare module "*.css" {
  const text: string
  export default text
}
