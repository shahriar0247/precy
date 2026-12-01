// Upload native VideoFrames directly to a GPU texture when the webview supports it.
// Canvas 2D remains the explicit compatibility fallback.
export function createVideoRenderer(canvas, mode) {
  if (mode === "canvas") {
    const context = canvas.getContext("2d", {
      alpha: false,
      desynchronized: true,
    });
    if (!context) throw Error("Cannot create the video presentation surface");
    return {
      name: "Canvas 2D",
      draw(frame, width, height) {
        context.drawImage(frame, 0, 0, width, height);
      },
      close() {},
    };
  }
  const gl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: false,
    depth: false,
    stencil: false,
    preserveDrawingBuffer: false,
    powerPreference: "high-performance",
    desynchronized: true,
  });
  if (!gl) throw Error("WebGL2 is unavailable");
  const shader = (type, source) => {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      gl.deleteShader(shader);
      throw Error("GPU video shader compilation failed");
    }
    return shader;
  };
  const vertex = shader(
    gl.VERTEX_SHADER,
    `#version 300 es
in vec2 position; out vec2 uv;
void main(){gl_Position=vec4(position,0,1);uv=vec2(position.x*.5+.5,.5-position.y*.5);}`,
  );
  const fragment = shader(
    gl.FRAGMENT_SHADER,
    `#version 300 es
precision mediump float; in vec2 uv; uniform sampler2D image; out vec4 color;
void main(){color=texture(image,uv);}`,
  );
  const program = gl.createProgram();
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS))
    throw Error("GPU video shader linking failed");
  gl.useProgram(program);
  const buffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.bufferData(
    gl.ARRAY_BUFFER,
    new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
    gl.STATIC_DRAW,
  );
  const position = gl.getAttribLocation(program, "position");
  gl.enableVertexAttribArray(position);
  gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
  const texture = gl.createTexture();
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.uniform1i(gl.getUniformLocation(program, "image"), 0);
  return {
    name: "WebGL2 video texture",
    draw(frame, width, height) {
      if (gl.isContextLost()) throw Error("GPU presentation context was lost");
      gl.viewport(0, 0, width, height);
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.RGBA,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        frame,
      );
      if (gl.getError() !== gl.NO_ERROR)
        throw Error("This webview cannot upload native VideoFrames to WebGL");
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    },
    close() {
      gl.deleteTexture(texture);
      gl.deleteBuffer(buffer);
      gl.deleteProgram(program);
      gl.deleteShader(vertex);
      gl.deleteShader(fragment);
    },
  };
}
