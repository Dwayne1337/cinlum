// MIT License

// Copyright (c) 2019-2021 bloc97
// All rights reserved.

// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:

// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.

// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

// Cinlum loads this after restoration and optional 2x upscaling. The
// statistics pass samples MAIN before restoration, in the same transfer domain.
//!DESC Anime4K-v4.0-De-Ring-Clamp
//!HOOK MAIN
//!BIND HOOKED
//!BIND STATSMAX

vec4 hook() {
    vec4 pixel = HOOKED_tex(HOOKED_pos);
    float luma = dot(vec3(0.299, 0.587, 0.114), pixel.rgb);
    float excess = max(luma - STATSMAX_tex(STATSMAX_pos).x, 0.0);
    return vec4(pixel.rgb - excess, pixel.a);
}
